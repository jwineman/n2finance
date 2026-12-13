//! Recursive portfolio domain model with per-node rebalance policies and netted trade roll-up.

mod account;
#[cfg(test)]
mod tests;

use crate::backtest::MAX_PORTFOLIO_ALLOCATIONS;
use crate::error::BacktestError;
use crate::models::AllocationInput;
use crate::price_table::{PriceLookup, TickerId};
use crate::strategy::{AccountPolicies, ActiveStrategy, LeverageMode, Strategy};
use crate::tax::TaxDragConfig;
use crate::yahoo_parse::normalize_ticker;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Maximum allowed nesting depth for recursive sub-portfolios.
pub const MAX_PORTFOLIO_DEPTH: usize = 8;
/// Maximum allowed total nodes (portfolio nodes + leaf slices) across a recursive portfolio tree.
pub const MAX_PORTFOLIO_NODES: usize = 40;
/// Maximum allowed strategies attached to a single portfolio node.
pub const MAX_PORTFOLIO_STRATEGIES: usize = 10;
/// Maximum allowed strategies across an entire recursive portfolio tree.
pub const MAX_TOTAL_STRATEGIES: usize = 24;
/// Maximum allowed volatility-lookback strategies (`RiskParity` + `VolatilityTargeting`) across
/// an entire recursive portfolio tree to bound per-day rolling covariance/volatility CPU cost.
pub const MAX_VOL_STRATEGIES: usize = 6;

/// "Close enough to zero" for dollar amounts ($0.000000001 — one billionth of a dollar).
pub(crate) const DOLLAR_EPSILON: f64 = 1e-9;

/// Smallest dollar amount ($0.000001 — one millionth of a dollar) worth showing as a `CASH`
/// holding or recording as a real buy/sell trade.
pub(crate) const REPORTABLE_DOLLAR_EPSILON: f64 = 1e-6;

/// Rounding-dust cutoff for share counts (one trillionth of a share).
pub(crate) const SHARE_EPSILON: f64 = 1e-12;

/// Smallest positive denominator considered safe for division.
pub(crate) const ZERO_DENOMINATOR_EPSILON: f64 = 1e-12;

/// Target of a slice inside a [`Portfolio`]: a leaf market ticker or a nested sub-portfolio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AllocationTarget {
    Ticker { symbol: String },
    Portfolio { portfolio: Box<Portfolio> },
}

/// A single weighted allocation entry in a [`Portfolio`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct PortfolioSlice {
    #[serde(flatten)]
    pub target: AllocationTarget,
    pub weight: f64,
}

/// Declarative, recursive portfolio definition supporting nested sub-portfolios and strategies.
///
/// Wire-level policies (`DividendReinvestment`, `TaxDrag`, `Leverage::MaxLeverage`) and daily
/// active strategies are partitioned once when constructing a runtime [`Account`] via
/// [`Account::from_portfolio`] / [`Account::from_portfolio_indexed`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct Portfolio {
    pub name: String,
    pub slices: Vec<PortfolioSlice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<Strategy>>", optional))]
    pub strategies: Vec<Strategy>,
}

/// Direction of a netted trade produced by [`Account::diff_trades`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TradeSide {
    Buy,
    Sell,
}

/// A single netted buy or sell order for one ticker rolled up across a portfolio tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct Trade {
    pub ticker: String,
    pub side: TradeSide,
    pub shares: f64,
    pub dollar_amount: f64,
    pub price: f64,
}

/// Describes why a rebalance executed on a given trading day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RebalanceTrigger {
    /// A slice drifted outside its configured drift band.
    DriftBand { ticker: String, drift_pct: f64 },
    /// A periodic calendar or fixed-interval rebalance fired.
    Calendar { strategy: String, drift_pct: f64 },
    /// A systematic signal/allocation strategy (Trend Following, Risk Parity, Vol Targeting) changed target weights.
    Signal { strategy: String },
}

impl RebalanceTrigger {
    /// Human-readable primary label for this trigger (ticker symbol for drift-band, strategy name otherwise).
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::DriftBand { ticker, .. } => ticker,
            Self::Calendar { strategy, .. } | Self::Signal { strategy } => strategy,
        }
    }

    /// Signed drift percentage when applicable (`None` for signal-driven weight changes).
    #[must_use]
    pub fn drift_pct(&self) -> Option<f64> {
        match self {
            Self::DriftBand { drift_pct, .. } | Self::Calendar { drift_pct, .. } => {
                Some(*drift_pct)
            }
            Self::Signal { .. } => None,
        }
    }
}

/// A live position inside an [`Account`] node.
#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    Leaf {
        id: Option<TickerId>,
        ticker: String,
        shares: f64,
    },
    SubAccount(Box<Account>),
}

/// One live slice inside an [`Account`], pairing base allocation weight, stateless exposure
/// multiplier (`0.0..=1.0`, preserved across independent strategy check schedules), and final
/// active target weight (which may exceed `1.0` when levered).
#[derive(Debug, Clone, PartialEq)]
pub struct Holding {
    pub base_target_weight: f64,
    pub exposure_scale: f64,
    pub active_target_weight: f64,
    pub position: Position,
}

/// Execution action requested by stateless strategies on an [`Account`] node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Action {
    /// Adjust direct holdings by strategy-computed dollar deltas (`deltas.len() == holdings.len()`)
    /// funded from/into `self.cash`, without performing a full rebalance or recording a trigger.
    AdjustSlices(Vec<f64>),
    /// Execute a full target-weight rebalance triggered by one or more strategies.
    Rebalance(Vec<RebalanceTrigger>),
}

/// Ephemeral per-day strategy actions and cash flows for one [`Account`] node and its children.
///
/// Kept strictly outside [`Account`] so daily scratchpad state cannot leak across trading days,
/// and consumed by value in [`DayTradePlan::execute`].
#[derive(Debug, Clone, Default, PartialEq)]
#[must_use]
pub struct DayTradePlan {
    pub(crate) action: Option<Action>,
    pub(crate) cash_flow: f64,
    /// Per-holding child plans aligned with `account.holdings` (`None` for leaf holdings).
    pub(crate) child_plans: Vec<Option<DayTradePlan>>,
}

impl DayTradePlan {
    /// Total external cash flow injected or withdrawn by DCA strategies across the tree on this day.
    #[must_use]
    pub fn cash_flow(&self) -> f64 {
        let child_sum: f64 = self.child_plans.iter().flatten().map(Self::cash_flow).sum();
        self.cash_flow + child_sum
    }

    /// Returns true if any node in the account tree requested a rebalance or slice adjustment.
    #[must_use]
    pub fn needs_rebalance(&self) -> bool {
        self.action.is_some() || self.child_plans.iter().flatten().any(Self::needs_rebalance)
    }

    /// Collects all distinct rebalance triggers requested across the account tree for this day.
    #[must_use]
    pub fn rebalance_triggers(&self) -> Vec<RebalanceTrigger> {
        let mut triggers = Vec::new();
        self.collect_all_rebalance_triggers(&mut triggers);
        triggers
    }

    /// Consumes this daily trade plan and executes any planned adjustments or rebalances
    /// against `account`, returning the clean post-trade [`Account`] directly.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn execute<P: PriceLookup>(
        self,
        account: &Account,
        prices: &P,
        date: &str,
    ) -> Result<Account, BacktestError> {
        account.rebalance_with_plan(&self, prices, date)
    }

    #[must_use]
    pub(crate) fn slice_adjustments(&self) -> &[f64] {
        match &self.action {
            Some(Action::AdjustSlices(deltas)) => deltas.as_slice(),
            None | Some(Action::Rebalance(_)) => &[],
        }
    }

    pub(crate) fn request_slice_adjustments(&mut self, holding_count: usize, deltas: Vec<f64>) {
        if deltas.len() != holding_count || deltas.iter().all(|d| d.abs() <= DOLLAR_EPSILON) {
            return;
        }
        match &mut self.action {
            None => {
                self.action = Some(Action::AdjustSlices(deltas));
            }
            Some(Action::AdjustSlices(existing)) => {
                for (slot, delta) in existing.iter_mut().zip(deltas) {
                    *slot += delta;
                }
            }
            Some(Action::Rebalance(_)) => {}
        }
    }

    pub(crate) fn request_rebalance(&mut self, trigger: RebalanceTrigger) {
        match &mut self.action {
            Some(Action::Rebalance(existing)) => {
                if !existing.contains(&trigger) {
                    existing.push(trigger);
                }
            }
            None | Some(Action::AdjustSlices(_)) => {
                self.action = Some(Action::Rebalance(vec![trigger]));
            }
        }
    }

    fn collect_all_rebalance_triggers(&self, out: &mut Vec<RebalanceTrigger>) {
        for child in self.child_plans.iter().flatten() {
            child.collect_all_rebalance_triggers(out);
        }
        if let Some(Action::Rebalance(triggers)) = &self.action {
            for trig in triggers {
                if !out.contains(trig) {
                    out.push(trig.clone());
                }
            }
        }
    }
}

/// Live recursive simulated portfolio state holding shares, cash, immutable [`AccountPolicies`],
/// and phase-ordered [`ActiveStrategy`] rules (with zero no-op policy variants).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Account {
    pub name: String,
    pub cash: f64,
    pub cash_target_weight: f64,
    pub policies: AccountPolicies,
    pub strategies: Vec<ActiveStrategy>,
    pub holdings: Vec<Holding>,
}

impl Portfolio {
    /// Converts a legacy flat allocation list into a [`Portfolio`], translating any
    /// `rebalance_threshold_pct` into a [`Strategy::DriftBandRebalance`] strategy.
    #[must_use]
    pub fn from_flat(
        name: impl Into<String>,
        allocations: &[AllocationInput],
        rebalance_threshold_pct: Option<f64>,
    ) -> Self {
        let slices = allocations
            .iter()
            .map(|a| PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: a.ticker.clone(),
                },
                weight: a.weight,
            })
            .collect();
        let strategies = match rebalance_threshold_pct {
            Some(threshold_pct) => vec![Strategy::DriftBandRebalance {
                name: format!("Drift Band ±{threshold_pct}%"),
                threshold_pct,
            }],
            None => Vec::new(),
        };
        Self {
            name: name.into(),
            slices,
            strategies,
        }
    }

    /// Validates this recursive specification and returns a normalized copy.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError`] if weights, tickers, depth, or strategies are invalid.
    pub fn validate(&self) -> Result<Self, BacktestError> {
        let mut unique_tickers = BTreeSet::new();
        let mut total_strategies = 0usize;
        let mut total_vol_strategies = 0usize;
        let mut total_nodes = 0usize;
        let normalized = self.validate_inner(
            0,
            &mut unique_tickers,
            &mut total_strategies,
            &mut total_vol_strategies,
            &mut total_nodes,
        )?;
        if unique_tickers.len() > MAX_PORTFOLIO_ALLOCATIONS {
            return Err(BacktestError::Validation(format!(
                "Portfolio may reference at most {MAX_PORTFOLIO_ALLOCATIONS} unique tickers (found {}).",
                unique_tickers.len()
            )));
        }
        if total_strategies > MAX_TOTAL_STRATEGIES {
            return Err(BacktestError::Validation(format!(
                "Portfolio tree may contain at most {MAX_TOTAL_STRATEGIES} strategies in total (found {total_strategies})."
            )));
        }
        if total_vol_strategies > MAX_VOL_STRATEGIES {
            return Err(BacktestError::Validation(format!(
                "Portfolio tree may contain at most {MAX_VOL_STRATEGIES} risk parity / volatility targeting strategies in total (found {total_vol_strategies})."
            )));
        }
        Ok(normalized)
    }

    fn validate_inner(
        &self,
        depth: usize,
        unique_tickers: &mut BTreeSet<String>,
        total_strategies: &mut usize,
        total_vol_strategies: &mut usize,
        total_nodes: &mut usize,
    ) -> Result<Self, BacktestError> {
        if depth > MAX_PORTFOLIO_DEPTH {
            return Err(BacktestError::Validation(format!(
                "Portfolio nesting depth cannot exceed {MAX_PORTFOLIO_DEPTH} levels."
            )));
        }

        *total_nodes = total_nodes.saturating_add(1);
        if *total_nodes > MAX_PORTFOLIO_NODES {
            return Err(BacktestError::Validation(format!(
                "Portfolio tree may contain at most {MAX_PORTFOLIO_NODES} total nodes."
            )));
        }

        let trimmed_name = self.name.trim();
        let name = if trimmed_name.is_empty() {
            "Custom Portfolio".to_string()
        } else {
            trimmed_name.chars().take(48).collect()
        };

        if self.slices.is_empty() {
            return Err(BacktestError::Validation(format!(
                "Portfolio '{name}' must contain at least one allocation."
            )));
        }
        if self.slices.len() > MAX_PORTFOLIO_ALLOCATIONS {
            return Err(BacktestError::Validation(format!(
                "Portfolio '{name}' may contain at most {MAX_PORTFOLIO_ALLOCATIONS} slices."
            )));
        }

        if self.strategies.len() > MAX_PORTFOLIO_STRATEGIES {
            return Err(BacktestError::Validation(format!(
                "Portfolio '{name}' may contain at most {MAX_PORTFOLIO_STRATEGIES} strategies."
            )));
        }

        let mut normalized_strategies = Vec::with_capacity(self.strategies.len());
        let mut has_risk_parity = false;
        let mut has_vol_targeting = false;
        let mut has_dividend_reinvestment = false;
        let mut has_tax_drag = false;
        let mut has_leverage = false;
        let mut has_fixed_leverage = false;
        for strategy in &self.strategies {
            let valid_strategy = strategy.validate()?;
            match &valid_strategy {
                Strategy::RiskParity { .. } => {
                    if has_risk_parity {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}' may attach at most one risk parity strategy."
                        )));
                    }
                    has_risk_parity = true;
                    *total_vol_strategies = total_vol_strategies.saturating_add(1);
                }
                Strategy::VolatilityTargeting { .. } => {
                    if has_vol_targeting {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}' may attach at most one volatility targeting strategy."
                        )));
                    }
                    has_vol_targeting = true;
                    *total_vol_strategies = total_vol_strategies.saturating_add(1);
                }
                Strategy::Leverage { mode, .. } => {
                    if has_leverage {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}' may attach at most one leverage strategy."
                        )));
                    }
                    has_leverage = true;
                    if !matches!(mode, LeverageMode::MaxLeverage { .. }) {
                        has_fixed_leverage = true;
                    }
                }
                Strategy::DividendReinvestment { .. } => {
                    if has_dividend_reinvestment {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}' may attach at most one dividend reinvestment strategy."
                        )));
                    }
                    has_dividend_reinvestment = true;
                }
                Strategy::TaxDrag { .. } => {
                    if depth > 0 {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}': Tax Drag may only be attached to the top-level portfolio (taxes settle once per account)."
                        )));
                    }
                    if has_tax_drag {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio '{name}' may attach at most one Tax Drag strategy."
                        )));
                    }
                    has_tax_drag = true;
                }
                _ => {}
            }
            if let Some(extra) = valid_strategy.extra_ticker() {
                unique_tickers.insert(extra.to_string());
            }
            normalized_strategies.push(valid_strategy);
        }

        if has_vol_targeting && has_fixed_leverage {
            return Err(BacktestError::Validation(format!(
                "Portfolio '{name}': use Leverage (Max Leverage) instead of Fixed Ratio or Fixed Debt alongside Volatility Targeting."
            )));
        }

        // Enforce canonical execution order (CashFlow -> BaseAllocation -> SignalOverlay ->
        // RiskScaling -> RebalanceCheck) while preserving relative order within each phase.
        normalized_strategies.sort_by_key(Strategy::phase);
        *total_strategies = total_strategies.saturating_add(normalized_strategies.len());
        if *total_strategies > MAX_TOTAL_STRATEGIES {
            return Err(BacktestError::Validation(format!(
                "Portfolio tree may contain at most {MAX_TOTAL_STRATEGIES} strategies in total."
            )));
        }

        let mut seen_sibling_tickers = HashSet::new();
        let mut normalized_slices = Vec::with_capacity(self.slices.len());
        let mut weight_sum = 0.0;

        for slice in &self.slices {
            if !slice.weight.is_finite() || slice.weight <= 0.0 {
                return Err(BacktestError::Validation(format!(
                    "Allocation weight in '{name}' must be greater than 0%."
                )));
            }
            let target = match &slice.target {
                AllocationTarget::Ticker { symbol } => {
                    *total_nodes = total_nodes.saturating_add(1);
                    if *total_nodes > MAX_PORTFOLIO_NODES {
                        return Err(BacktestError::Validation(format!(
                            "Portfolio tree may contain at most {MAX_PORTFOLIO_NODES} total nodes."
                        )));
                    }
                    let ticker = normalize_ticker(symbol)?;
                    if !seen_sibling_tickers.insert(ticker.clone()) {
                        return Err(BacktestError::Validation(format!(
                            "Duplicate ticker '{ticker}' in portfolio '{name}'."
                        )));
                    }
                    unique_tickers.insert(ticker.clone());
                    AllocationTarget::Ticker { symbol: ticker }
                }
                AllocationTarget::Portfolio { portfolio } => {
                    let child = portfolio.validate_inner(
                        depth + 1,
                        unique_tickers,
                        total_strategies,
                        total_vol_strategies,
                        total_nodes,
                    )?;
                    AllocationTarget::Portfolio {
                        portfolio: Box::new(child),
                    }
                }
            };
            weight_sum += slice.weight;
            normalized_slices.push(PortfolioSlice {
                target,
                weight: slice.weight,
            });
        }

        if (weight_sum - 100.0).abs() > 0.05 {
            return Err(BacktestError::Validation(format!(
                "Portfolio '{name}' allocations must add up to 100% (currently {weight_sum:.2}%)."
            )));
        }

        // Normalize minor rounding residuals (e.g. 33.33 + 33.33 + 33.34)
        for slice in &mut normalized_slices {
            slice.weight = (slice.weight / weight_sum) * 100.0;
        }

        Ok(Self {
            name,
            slices: normalized_slices,
            strategies: normalized_strategies,
        })
    }

    /// Returns all unique leaf market tickers required anywhere in this portfolio tree (including strategy cash tickers).
    #[must_use]
    pub fn leaf_tickers(&self) -> Vec<String> {
        let mut out = BTreeSet::new();
        self.collect_leaf_tickers(&mut out);
        out.into_iter().collect()
    }

    fn collect_leaf_tickers(&self, out: &mut BTreeSet<String>) {
        for strategy in &self.strategies {
            if let Some(extra) = strategy.extra_ticker() {
                out.insert(extra.to_string());
            }
        }
        for slice in &self.slices {
            match &slice.target {
                AllocationTarget::Ticker { symbol } => {
                    out.insert(symbol.clone());
                }
                AllocationTarget::Portfolio { portfolio } => {
                    portfolio.collect_leaf_tickers(out);
                }
            }
        }
    }

    /// Computes effective look-through weights (summing to 100%) for all leaf tickers in the tree.
    #[must_use]
    pub fn effective_leaf_allocations(&self) -> Vec<AllocationInput> {
        let mut totals = BTreeMap::new();
        self.accumulate_leaf_weights(1.0, &mut totals);
        totals
            .into_iter()
            .map(|(ticker, weight)| AllocationInput { ticker, weight })
            .collect()
    }

    fn accumulate_leaf_weights(&self, scale: f64, totals: &mut BTreeMap<String, f64>) {
        for slice in &self.slices {
            let scaled = scale * slice.weight;
            match &slice.target {
                AllocationTarget::Ticker { symbol } => {
                    *totals.entry(symbol.clone()).or_insert(0.0) += scaled;
                }
                AllocationTarget::Portfolio { portfolio } => {
                    portfolio.accumulate_leaf_weights(scaled / 100.0, totals);
                }
            }
        }
    }

    /// Returns true if any node in this portfolio tree uses a `TrendFollowing` strategy.
    #[must_use]
    pub fn has_trend_strategy(&self) -> bool {
        let local = self
            .strategies
            .iter()
            .any(|s| matches!(s, Strategy::TrendFollowing { .. }));
        local
            || self.slices.iter().any(|slice| match &slice.target {
                AllocationTarget::Ticker { .. } => false,
                AllocationTarget::Portfolio { portfolio } => portfolio.has_trend_strategy(),
            })
    }

    /// Returns the account-level [`TaxDragConfig`] attached to the root portfolio, if any.
    #[must_use]
    pub fn tax_drag_config(&self) -> Option<TaxDragConfig> {
        self.strategies.iter().find_map(|s| match s {
            Strategy::TaxDrag {
                name,
                lot_method,
                short_term_rate_pct,
                long_term_rate_pct,
                dividend_rate_pct,
            } => Some(TaxDragConfig {
                name: name.clone(),
                lot_method: *lot_method,
                short_term_rate_pct: *short_term_rate_pct,
                long_term_rate_pct: *long_term_rate_pct,
                dividend_rate_pct: *dividend_rate_pct,
            }),
            _ => None,
        })
    }

    /// Returns true if any node in this portfolio tree uses a continuous or regime strategy
    /// (`RiskParity`, `VolatilityTargeting`, `Leverage`, or `TrendFollowing`) that benefits from
    /// telemetry snapshots.
    #[must_use]
    pub fn has_telemetry_strategy(&self) -> bool {
        let local = self.strategies.iter().any(|s| {
            matches!(
                s,
                Strategy::RiskParity { .. }
                    | Strategy::VolatilityTargeting { .. }
                    | Strategy::Leverage { .. }
                    | Strategy::TrendFollowing { .. }
            )
        });
        local
            || self.slices.iter().any(|slice| match &slice.target {
                AllocationTarget::Ticker { .. } => false,
                AllocationTarget::Portfolio { portfolio } => portfolio.has_telemetry_strategy(),
            })
    }
}
