//! Recursive portfolio domain model with per-node rebalance policies and netted trade roll-up.

use crate::backtest::MAX_PORTFOLIO_ALLOCATIONS;
use crate::error::BacktestError;
use crate::models::AllocationInput;
use crate::strategy::{
    BorrowRate, DividendPolicy, LeverageMode, Strategy, water_fill_slice_deltas,
};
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
///
/// Computers store decimals (`f64`) with tiny rounding leftovers (for example, `0.1 + 0.2 - 0.3`
/// leaves `0.000000000000000055` instead of exact `0.0`). Checking `amount > DOLLAR_EPSILON`
/// instead of `amount > 0.0` ignores that math dust so we never place fake $0.00 trades.
pub(crate) const DOLLAR_EPSILON: f64 = 1e-9;

/// Smallest dollar amount ($0.000001 — one millionth of a dollar) worth showing as a `CASH`
/// holding or recording as a real buy/sell trade.
///
/// Anything smaller than this is invisible rounding dust left over after splitting money across
/// holdings, so ignoring it keeps trade logs and cash balances clean.
pub(crate) const REPORTABLE_DOLLAR_EPSILON: f64 = 1e-6;

/// Same "close enough to zero" rounding-dust cutoff as [`DOLLAR_EPSILON`], but for share counts
/// (one trillionth of a share).
const SHARE_EPSILON: f64 = 1e-12;

/// Smallest positive number (one trillionth) we consider safe to divide by.
///
/// Dividing by zero (or by floating-point dust like `0.0000000000000001`) explodes into infinity
/// or `NaN`, so we check `denominator > ZERO_DENOMINATOR_EPSILON` before dividing.
pub(crate) const ZERO_DENOMINATOR_EPSILON: f64 = 1e-12;

/// Target of a slice inside a [`Portfolio`]: a leaf market ticker or a nested sub-portfolio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AllocationTarget {
    Ticker { symbol: String },
    Portfolio { portfolio: Box<Portfolio> },
}

/// A single weighted allocation entry in a [`Portfolio`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioSlice {
    #[serde(flatten)]
    pub target: AllocationTarget,
    pub weight: f64,
}

/// Declarative, recursive portfolio definition supporting nested sub-portfolios and strategies.
///
/// All rebalancing (drift-band, time-based, trend, risk parity, vol targeting) is expressed as
/// entries in `strategies` and executed through [`Strategy::apply`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portfolio {
    pub name: String,
    pub slices: Vec<PortfolioSlice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strategies: Vec<Strategy>,
}

/// Direction of a netted trade produced by [`Account::diff_trades`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeSide {
    Buy,
    Sell,
}

/// A single netted buy or sell order for one ticker rolled up across a portfolio tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trade {
    pub ticker: String,
    pub side: TradeSide,
    pub shares: f64,
    pub dollar_amount: f64,
    pub price: f64,
}

/// Describes why a rebalance executed on a given trading day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/// A live position inside a [`Account`] node.
#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    Leaf { ticker: String, shares: f64 },
    SubAccount(Box<Account>),
}

/// One live slice inside a [`Account`], pairing base allocation weight, stateless exposure
/// multiplier (`0.0..=1.0`, preserved across independent strategy check schedules), and final
/// active target weight (which may exceed `1.0` when levered).
#[derive(Debug, Clone, PartialEq)]
pub struct Holding {
    pub base_target_weight: f64,
    pub exposure_scale: f64,
    pub active_target_weight: f64,
    pub position: Position,
}

/// Execution action requested by stateless strategies on a [`Account`] node.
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
    pub fn execute(
        self,
        account: &Account,
        prices: &BTreeMap<String, f64>,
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

/// Live recursive simulated portfolio state holding shares, cash, and active weights.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    pub cash: f64,
    pub cash_target_weight: f64,
    pub strategies: Vec<Strategy>,
    pub holdings: Vec<Holding>,
}

fn lookup_price(
    prices: &BTreeMap<String, f64>,
    ticker: &str,
    date: &str,
) -> Result<f64, BacktestError> {
    prices
        .get(ticker)
        .copied()
        .filter(|p| p.is_finite() && *p > 0.0)
        .ok_or_else(|| BacktestError::MissingPrice {
            ticker: ticker.to_string(),
            date: date.to_string(),
        })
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

    /// Returns true if any node in this portfolio tree has any strategy attached.
    #[must_use]
    pub fn has_any_strategy(&self) -> bool {
        if !self.strategies.is_empty() {
            return true;
        }
        self.slices.iter().any(|slice| match &slice.target {
            AllocationTarget::Ticker { .. } => false,
            AllocationTarget::Portfolio { portfolio } => portfolio.has_any_strategy(),
        })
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

impl Account {
    /// Initializes a live recursive [`Account`] tree from a validated [`Portfolio`] at inception prices.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf ticker price is missing.
    pub fn from_portfolio(
        spec: &Portfolio,
        initial_capital: f64,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let mut holdings = Vec::with_capacity(spec.slices.len());
        for slice in &spec.slices {
            let target_weight = slice.weight / 100.0;
            let slice_capital = initial_capital * target_weight;
            let position = match &slice.target {
                AllocationTarget::Ticker { symbol } => {
                    let price = lookup_price(prices, symbol, date)?;
                    Position::Leaf {
                        ticker: symbol.clone(),
                        shares: slice_capital / price,
                    }
                }
                AllocationTarget::Portfolio { portfolio } => Position::SubAccount(Box::new(
                    Self::from_portfolio(portfolio, slice_capital, prices, date)?,
                )),
            };
            holdings.push(Holding {
                base_target_weight: target_weight,
                exposure_scale: 1.0,
                active_target_weight: target_weight,
                position,
            });
        }

        let mut strategies = spec.strategies.clone();
        strategies.sort_by_key(Strategy::phase);

        Ok(Self {
            name: spec.name.clone(),
            cash: 0.0,
            cash_target_weight: 0.0,
            strategies,
            holdings,
        })
    }

    /// Computes total market value (holdings + cash) recursively.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn total_value(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<f64, BacktestError> {
        let mut total = self.cash;
        for holding in &self.holdings {
            total += holding.value(prices, date)?;
        }
        Ok(total)
    }

    /// Rolls up market value per unique leaf ticker across the tree (plus `"CASH"` when non-negligible).
    /// Returns aggregated share counts per leaf ticker across this portfolio and all sub-portfolios.
    #[must_use]
    pub fn leaf_shares(&self) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        self.accumulate_leaf_shares(&mut out);
        out
    }

    fn accumulate_leaf_shares(&self, out: &mut BTreeMap<String, f64>) {
        for holding in &self.holdings {
            match &holding.position {
                Position::Leaf { ticker, shares } => {
                    *out.entry(ticker.clone()).or_insert(0.0) += *shares;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_leaf_shares(out);
                }
            }
        }
    }

    /// Returns dollar value per leaf ticker (including non-zero cash) across the portfolio tree.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn leaf_values(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<BTreeMap<String, f64>, BacktestError> {
        let mut out = BTreeMap::new();
        self.accumulate_leaf_values(prices, date, &mut out)?;
        Ok(out)
    }

    fn accumulate_leaf_values(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
        out: &mut BTreeMap<String, f64>,
    ) -> Result<(), BacktestError> {
        if self.cash.abs() > REPORTABLE_DOLLAR_EPSILON {
            *out.entry("CASH".to_string()).or_insert(0.0) += self.cash;
        }
        for holding in &self.holdings {
            match &holding.position {
                Position::Leaf { ticker, shares } => {
                    let price = lookup_price(prices, ticker, date)?;
                    *out.entry(ticker.clone()).or_insert(0.0) += shares * price;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_leaf_values(prices, date, out)?;
                }
            }
        }
        Ok(())
    }

    /// Computes rolled-up percentage weights (`0..=100`) per unique leaf ticker across the tree.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    /// Returns total cash across this portfolio and all nested sub-portfolios
    /// (negative when levered on margin).
    #[must_use]
    pub fn total_cash(&self) -> f64 {
        let mut cash = self.cash;
        for holding in &self.holdings {
            if let Position::SubAccount(sub) = &holding.position {
                cash += sub.total_cash();
            }
        }
        cash
    }

    pub fn leaf_weights_pct(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<BTreeMap<String, f64>, BacktestError> {
        let total = self.total_value(prices, date)?;
        let values = self.leaf_values(prices, date)?;
        if total <= ZERO_DENOMINATOR_EPSILON {
            return Ok(BTreeMap::new());
        }
        let mut pcts: BTreeMap<String, f64> = values
            .into_iter()
            .map(|(k, v)| (k, (v / total) * 100.0))
            .collect();
        let cash_pct = (self.total_cash() / total) * 100.0;
        if cash_pct.abs() >= 0.05 {
            pcts.insert("CASH".to_string(), cash_pct);
        }
        Ok(pcts)
    }

    /// Total invested market value as a percentage of total portfolio equity
    /// (`0.0` = all cash, `100.0` = unlevered full investment, `> 100.0` = margin leverage).
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf ticker price is missing.
    pub fn gross_exposure_pct(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<f64, BacktestError> {
        let total = self.total_value(prices, date)?;
        if total <= ZERO_DENOMINATOR_EPSILON {
            return Ok(0.0);
        }
        let invested = (total - self.total_cash()).max(0.0);
        Ok((invested / total) * 100.0)
    }

    /// Computes equal-weighted portfolio-wide trend breadth (`0.0..=1.0`) and per-leaf-ticker
    /// effective trend exposure (`0.0..=1.0`) by propagating `exposure_scale` down the tree.
    ///
    /// Equal-weighting across eligible tickers matches Volatility Targeting's breadth signal and
    /// prevents a high-Risk-Parity-weight low-volatility asset (such as `USFR`) from pinning the
    /// portfolio trend reading at `1.0` while risky sleeves are out of the market.
    #[must_use]
    pub fn trend_exposure_summary(&self) -> (f64, BTreeMap<String, f64>) {
        let mut by_ticker: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        self.accumulate_trend_exposure(1.0, 1.0, &mut by_ticker);

        let mut per_ticker = BTreeMap::new();
        let mut breadth_sum = 0.0;

        for (ticker, (w_sum, w_exp_sum)) in by_ticker {
            if w_sum > ZERO_DENOMINATOR_EPSILON {
                let avg = (w_exp_sum / w_sum).clamp(0.0, 1.0);
                let rounded = (avg * 10_000.0).round() / 10_000.0;
                per_ticker.insert(ticker, rounded);
                breadth_sum += avg;
            }
        }

        let portfolio_exposure = if per_ticker.is_empty() {
            1.0
        } else {
            (breadth_sum / (per_ticker.len() as f64)).clamp(0.0, 1.0)
        };
        (
            (portfolio_exposure * 10_000.0).round() / 10_000.0,
            per_ticker,
        )
    }

    fn accumulate_trend_exposure(
        &self,
        parent_weight: f64,
        parent_scale: f64,
        out: &mut BTreeMap<String, (f64, f64)>,
    ) {
        for holding in &self.holdings {
            let eff_weight = parent_weight * holding.base_target_weight;
            let eff_scale = (parent_scale * holding.exposure_scale).clamp(0.0, 1.0);
            match &holding.position {
                Position::Leaf { ticker, .. } => {
                    let entry = out.entry(ticker.clone()).or_insert((0.0, 0.0));
                    entry.0 += eff_weight;
                    entry.1 += eff_weight * eff_scale;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_trend_exposure(eff_weight, eff_scale, out);
                }
            }
        }
    }

    /// Returns the explicit [`BorrowRate`] attached directly to this node via [`Strategy::Leverage`],
    /// if any.
    fn explicit_borrow_rate(&self) -> Option<BorrowRate> {
        self.strategies.iter().find_map(|s| match s {
            Strategy::Leverage { borrow_rate, .. } => Some(*borrow_rate),
            _ => None,
        })
    }

    /// Returns a new [`Account`] with daily risk-free return accrued on positive cash balances
    /// and margin financing cost (from any attached [`Strategy::Leverage`] [`BorrowRate`], or
    /// `^IRX + 0%` for legacy unconfigured margin) accrued on negative cash balances across the tree.
    #[must_use]
    pub fn accrue_cash(self, daily_rf_rate: f64) -> Self {
        let default_legacy_borrow = BorrowRate::RiskFreePlusSpread { spread_pct: 0.0 };
        self.accrue_cash_with_borrow(daily_rf_rate, default_legacy_borrow)
    }

    fn accrue_cash_with_borrow(self, daily_rf_rate: f64, inherited_borrow: BorrowRate) -> Self {
        let effective_borrow = self.explicit_borrow_rate().unwrap_or(inherited_borrow);
        let cash = if self.cash > DOLLAR_EPSILON {
            self.cash * (1.0 + daily_rf_rate)
        } else if self.cash < -DOLLAR_EPSILON {
            let daily_borrow = effective_borrow.daily_rate(daily_rf_rate);
            self.cash * (1.0 + daily_borrow)
        } else {
            self.cash
        };
        let holdings = self
            .holdings
            .into_iter()
            .map(|h| Holding {
                position: match h.position {
                    Position::SubAccount(sub) => Position::SubAccount(Box::new(
                        sub.accrue_cash_with_borrow(daily_rf_rate, effective_borrow),
                    )),
                    leaf @ Position::Leaf { .. } => leaf,
                },
                ..h
            })
            .collect();
        Self {
            cash,
            holdings,
            ..self
        }
    }

    /// Returns a new [`Account`] with all cash, margin debt, and share holdings across the tree
    /// zeroed out after a margin wipeout (`equity <= $0`).
    #[must_use]
    pub fn liquidate_to_zero(self) -> Self {
        let holdings = self
            .holdings
            .into_iter()
            .map(|h| Holding {
                active_target_weight: 0.0,
                position: match h.position {
                    Position::Leaf { ticker, .. } => Position::Leaf {
                        ticker,
                        shares: 0.0,
                    },
                    Position::SubAccount(sub) => {
                        Position::SubAccount(Box::new(sub.liquidate_to_zero()))
                    }
                },
                ..h
            })
            .collect();
        Self {
            cash: 0.0,
            cash_target_weight: 1.0,
            holdings,
            ..self
        }
    }

    /// Returns the explicit [`DividendPolicy`] attached directly to this node, if any.
    fn explicit_dividend_policy(&self) -> Option<DividendPolicy> {
        self.strategies.iter().find_map(|s| match s {
            Strategy::DividendReinvestment { policy, .. } => Some(*policy),
            _ => None,
        })
    }

    /// Processes ex-dividend cash payouts across the account tree, returning the updated
    /// [`Account`] value:
    /// - The root starts with [`DividendPolicy::default`] (`WaterFill`), and any node carrying
    ///   [`Strategy::DividendReinvestment`] sets the active [`DividendPolicy`] for its subtree.
    /// - Under [`DividendPolicy::Drip`], each leaf reinvests its cash dividend back into the same
    ///   paying ticker.
    /// - Under [`DividendPolicy::WaterFill`], cash dividends are pooled and deployed into the most
    ///   underweight active slices via [`Self::water_fill_cash`].
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn apply_dividends(
        self,
        ex_div_prices: &BTreeMap<String, f64>,
        day_div_yields: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let (next, _) = self.apply_dividends_with_total(ex_div_prices, day_div_yields, date)?;
        Ok(next)
    }

    /// Processes ex-dividend cash payouts across the account tree, returning `(next_account,
    /// gross_dividends_cash)` where `gross_dividends_cash` is the total dollar dividends paid
    /// across both DRIP and Water-Fill leaves for taxable income accounting.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn apply_dividends_with_total(
        self,
        ex_div_prices: &BTreeMap<String, f64>,
        day_div_yields: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(Self, f64), BacktestError> {
        if day_div_yields.is_empty() {
            return Ok((self, 0.0));
        }
        let (mut next, pooled_cash, gross_dividends) = self.route_dividends(
            DividendPolicy::default(),
            ex_div_prices,
            day_div_yields,
            date,
        )?;
        if pooled_cash > DOLLAR_EPSILON {
            next = next.water_fill_cash(pooled_cash, ex_div_prices, date)?;
        }
        Ok((next, gross_dividends))
    }

    fn route_dividends(
        self,
        inherited_policy: DividendPolicy,
        ex_div_prices: &BTreeMap<String, f64>,
        day_div_yields: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(Self, f64, f64), BacktestError> {
        let own_policy = self.explicit_dividend_policy();
        let effective_policy = own_policy.unwrap_or(inherited_policy);
        let mut pooled_cash = 0.0;
        let mut gross_dividends = 0.0;
        let mut next_holdings = Vec::with_capacity(self.holdings.len());

        for holding in self.holdings {
            match holding.position {
                Position::Leaf { ticker, mut shares } => {
                    if shares > SHARE_EPSILON
                        && let Some(&y) = day_div_yields.get(&ticker)
                        && y > 0.0
                        && y < 1.0
                    {
                        let price = lookup_price(ex_div_prices, &ticker, date)?;
                        let cash_div = shares * price * (y / (1.0 - y));
                        gross_dividends += cash_div;
                        match effective_policy {
                            DividendPolicy::Drip => shares += cash_div / price,
                            DividendPolicy::WaterFill => pooled_cash += cash_div,
                        }
                    }
                    next_holdings.push(Holding {
                        position: Position::Leaf { ticker, shares },
                        ..holding
                    });
                }
                Position::SubAccount(sub) => {
                    let (next_sub, child_pool, child_gross) =
                        sub.route_dividends(effective_policy, ex_div_prices, day_div_yields, date)?;
                    pooled_cash += child_pool;
                    gross_dividends += child_gross;
                    next_holdings.push(Holding {
                        position: Position::SubAccount(Box::new(next_sub)),
                        ..holding
                    });
                }
            }
        }

        let mut next = Self {
            holdings: next_holdings,
            ..self
        };
        // If a sub-account explicitly overrides an ancestor's DRIP policy with WaterFill,
        // deploy its pooled dividends across its own slices instead of pooling up to a DRIP parent.
        if own_policy == Some(DividendPolicy::WaterFill)
            && inherited_policy == DividendPolicy::Drip
            && pooled_cash > DOLLAR_EPSILON
        {
            next = next.water_fill_cash(pooled_cash, ex_div_prices, date)?;
            pooled_cash = 0.0;
        }

        Ok((next, pooled_cash, gross_dividends))
    }

    /// Deducts `tax_amount` dollars from the portfolio (capped at positive net equity):
    /// spends positive cash at each node first, then sells remaining positive holdings pro-rata
    /// by current market value so sleeve weights stay intact without triggering a rebalance.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn pay_tax(
        self,
        tax_amount: f64,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        if !tax_amount.is_finite() || tax_amount <= DOLLAR_EPSILON {
            return Ok(self);
        }
        let total_val = self.total_value(prices, date)?;
        if total_val <= DOLLAR_EPSILON {
            return Ok(self);
        }
        let effective_tax = tax_amount.min(total_val);
        let cash_used = self.cash.max(0.0).min(effective_tax);
        let next_cash = self.cash - cash_used;
        let remaining = (effective_tax - cash_used).max(0.0);
        if remaining <= DOLLAR_EPSILON {
            return Ok(Self {
                cash: next_cash,
                ..self
            });
        }

        let mut slice_vals = Vec::with_capacity(self.holdings.len());
        let mut positive_holdings_total = 0.0;
        for holding in &self.holdings {
            let val = holding.value(prices, date)?.max(0.0);
            positive_holdings_total += val;
            slice_vals.push(val);
        }
        if positive_holdings_total <= DOLLAR_EPSILON {
            return Ok(Self {
                cash: next_cash,
                ..self
            });
        }

        let mut next_holdings = Vec::with_capacity(self.holdings.len());
        for (holding, val) in self.holdings.into_iter().zip(slice_vals) {
            if val <= DOLLAR_EPSILON {
                next_holdings.push(holding);
                continue;
            }
            let slice_tax = (remaining * (val / positive_holdings_total)).min(val);
            let next_pos = match holding.position {
                Position::Leaf { ticker, shares } => {
                    let sell_fraction = (slice_tax / val).clamp(0.0, 1.0);
                    Position::Leaf {
                        ticker,
                        shares: (shares * (1.0 - sell_fraction)).max(0.0),
                    }
                }
                Position::SubAccount(sub) => {
                    Position::SubAccount(Box::new(sub.pay_tax(slice_tax, prices, date)?))
                }
            };
            next_holdings.push(Holding {
                position: next_pos,
                ..holding
            });
        }

        Ok(Self {
            cash: next_cash,
            holdings: next_holdings,
            ..self
        })
    }

    fn water_fill_cash(
        self,
        cash_amount: f64,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        if !cash_amount.is_finite() || cash_amount <= DOLLAR_EPSILON {
            return Ok(self);
        }

        let mut slice_values = Vec::with_capacity(self.holdings.len());
        let mut active_weights = Vec::with_capacity(self.holdings.len());
        for holding in &self.holdings {
            slice_values.push(holding.value(prices, date)?);
            active_weights.push(holding.active_target_weight.max(0.0));
        }

        let deltas = water_fill_slice_deltas(&slice_values, &active_weights, cash_amount);
        let mut deployed = 0.0;
        let mut next_holdings = Vec::with_capacity(self.holdings.len());

        for (holding, delta) in self.holdings.into_iter().zip(deltas) {
            if delta <= DOLLAR_EPSILON {
                next_holdings.push(holding);
                continue;
            }
            match holding.position {
                Position::Leaf { ticker, shares } => {
                    let price = lookup_price(prices, &ticker, date)?;
                    deployed += delta;
                    next_holdings.push(Holding {
                        position: Position::Leaf {
                            ticker,
                            shares: shares + delta / price,
                        },
                        ..holding
                    });
                }
                Position::SubAccount(sub) => {
                    let next_sub = sub.water_fill_cash(delta, prices, date)?;
                    deployed += delta;
                    next_holdings.push(Holding {
                        position: Position::SubAccount(Box::new(next_sub)),
                        ..holding
                    });
                }
            }
        }

        let leftover = (cash_amount - deployed).max(0.0);
        Ok(Self {
            cash: self.cash + leftover,
            holdings: next_holdings,
            ..self
        })
    }

    /// Returns the fraction (`0.0..=1.0`) of base risky allocation currently invested across
    /// this portfolio tree (excluding cash and zero-base synthetic cash-parking slices).
    #[must_use]
    pub(crate) fn effective_exposure(&self) -> f64 {
        let mut base_sum = 0.0;
        let mut active_sum = 0.0;
        for holding in &self.holdings {
            if holding.base_target_weight <= 0.0 {
                continue;
            }
            base_sum += holding.base_target_weight;
            let child_exp = match &holding.position {
                Position::Leaf { .. } => holding.exposure_scale.clamp(0.0, 1.0),
                Position::SubAccount(sub) => {
                    (holding.exposure_scale * sub.effective_exposure()).clamp(0.0, 1.0)
                }
            };
            active_sum += holding.base_target_weight * child_exp;
        }
        if base_sum <= ZERO_DENOMINATOR_EPSILON {
            0.0
        } else {
            (active_sum / base_sum).clamp(0.0, 1.0)
        }
    }

    /// Computes normalized look-through base weights per leaf ticker for volatility estimation.
    #[must_use]
    pub(crate) fn lookthrough_base_leaf_weights(&self) -> BTreeMap<String, f64> {
        let mut totals = BTreeMap::new();
        self.accumulate_lookthrough_base_weights(1.0, &mut totals);
        let sum: f64 = totals.values().copied().sum();
        if sum > ZERO_DENOMINATOR_EPSILON {
            for w in totals.values_mut() {
                *w /= sum;
            }
        }
        totals
    }

    fn accumulate_lookthrough_base_weights(&self, scale: f64, totals: &mut BTreeMap<String, f64>) {
        for holding in &self.holdings {
            if holding.base_target_weight <= 0.0 {
                continue;
            }
            let scaled = scale * holding.base_target_weight;
            match &holding.position {
                Position::Leaf { ticker, .. } => {
                    *totals.entry(ticker.clone()).or_insert(0.0) += scaled;
                }
                Position::SubAccount(sub) => {
                    sub.accumulate_lookthrough_base_weights(scaled, totals);
                }
            }
        }
    }

    /// Declaratively computes the netted buy/sell trades required to move from `before` to `after`.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any traded ticker is missing a valid price.
    pub fn diff_trades(
        before: &Self,
        after: &Self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Vec<Trade>, BacktestError> {
        let before_shares = before.leaf_shares();
        let after_shares = after.leaf_shares();
        let tickers: BTreeSet<&str> = before_shares
            .keys()
            .chain(after_shares.keys())
            .map(String::as_str)
            .collect();

        let mut trades = Vec::new();
        for ticker in tickers {
            let share_delta = after_shares.get(ticker).copied().unwrap_or(0.0)
                - before_shares.get(ticker).copied().unwrap_or(0.0);
            if share_delta.abs() <= SHARE_EPSILON {
                continue;
            }
            let price = lookup_price(prices, ticker, date)?;
            let dollar_delta = share_delta * price;
            if dollar_delta.abs() < REPORTABLE_DOLLAR_EPSILON {
                continue;
            }
            let side = if share_delta > 0.0 {
                TradeSide::Buy
            } else {
                TradeSide::Sell
            };
            trades.push(Trade {
                ticker: ticker.to_string(),
                side,
                shares: share_delta.abs(),
                dollar_amount: dollar_delta.abs(),
                price,
            });
        }
        Ok(trades)
    }

    /// Evaluates per-node rebalance rules across the tree with an empty daily plan (no-op unless
    /// depleted), returning the updated [`Account`] directly.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any leaf price is missing.
    pub fn rebalance(
        &self,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        self.rebalance_with_plan(&DayTradePlan::default(), prices, date)
    }

    pub(crate) fn rebalance_with_plan(
        &self,
        plan: &DayTradePlan,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<Self, BacktestError> {
        let mut next = self.clone();
        next.rebalance_node(plan, prices, date)?;
        Ok(next)
    }

    fn rebalance_node(
        &mut self,
        plan: &DayTradePlan,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(), BacktestError> {
        let total_value = self.total_value(prices, date)?;
        if total_value <= DOLLAR_EPSILON {
            // Portfolio depleted (e.g. DCA withdrawal exhausted balance)
            self.rebalance_to_value(0.0, prices, date)?;
            return Ok(());
        }

        match &plan.action {
            Some(Action::Rebalance(_)) => {
                self.rebalance_to_value(total_value, prices, date)?;
                return Ok(());
            }
            Some(Action::AdjustSlices(deltas)) => {
                let mut applied_total = 0.0;
                for (holding, &delta_dollars) in self.holdings.iter_mut().zip(deltas.iter()) {
                    if delta_dollars.abs() > DOLLAR_EPSILON {
                        holding.adjust_by_dollars(delta_dollars, prices, date)?;
                        applied_total += delta_dollars;
                    }
                }
                self.cash -= applied_total;
            }
            None => {}
        }

        // Parent did not rebalance; still execute any pending actions on nested sub-portfolios.
        let empty_plan = DayTradePlan::default();
        for (i, holding) in self.holdings.iter_mut().enumerate() {
            if let Position::SubAccount(sub) = &mut holding.position {
                let child_plan = plan
                    .child_plans
                    .get(i)
                    .and_then(Option::as_ref)
                    .unwrap_or(&empty_plan);
                sub.rebalance_node(child_plan, prices, date)?;
            }
        }
        Ok(())
    }

    fn rebalance_to_value(
        &mut self,
        target_total: f64,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(), BacktestError> {
        let clamped_total = target_total.max(0.0);
        self.cash = clamped_total * self.cash_target_weight;

        for holding in &mut self.holdings {
            let target_child_val = clamped_total * holding.active_target_weight;
            match &mut holding.position {
                Position::Leaf { ticker, shares } => {
                    let price = lookup_price(prices, ticker, date)?;
                    *shares = target_child_val / price;
                }
                Position::SubAccount(sub) => {
                    sub.rebalance_to_value(target_child_val, prices, date)?;
                }
            }
        }
        Ok(())
    }
}

impl Holding {
    /// Returns a human-readable label for this slice (ticker symbol or sub-portfolio name).
    #[must_use]
    pub fn label(&self) -> &str {
        match &self.position {
            Position::Leaf { ticker, .. } => ticker,
            Position::SubAccount(sub) => &sub.name,
        }
    }

    /// Computes the current dollar value of this slice.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::MissingPrice`] if any required leaf price is missing.
    pub fn value(&self, prices: &BTreeMap<String, f64>, date: &str) -> Result<f64, BacktestError> {
        match &self.position {
            Position::Leaf { ticker, shares } => {
                let price = lookup_price(prices, ticker, date)?;
                Ok(shares * price)
            }
            Position::SubAccount(sub) => sub.total_value(prices, date),
        }
    }

    fn adjust_by_dollars(
        &mut self,
        delta_dollars: f64,
        prices: &BTreeMap<String, f64>,
        date: &str,
    ) -> Result<(), BacktestError> {
        match &mut self.position {
            Position::Leaf { ticker, shares } => {
                let price = lookup_price(prices, ticker, date)?;
                let current_val = *shares * price;
                let next_val = (current_val + delta_dollars).max(0.0);
                *shares = next_val / price;
            }
            Position::SubAccount(sub) => {
                let current_val = sub.total_value(prices, date)?;
                let next_val = (current_val + delta_dollars).max(0.0);
                sub.rebalance_to_value(next_val, prices, date)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TrendRebalanceFreq;
    use crate::test_support::{drift_band, portfolio, sub_slice, ticker_slice};

    fn prices(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
        pairs.iter().map(|(k, v)| ((*k).to_string(), *v)).collect()
    }

    #[test]
    fn from_flat_normalizes_rebalance_threshold_into_drift_band_strategy() {
        let flat = Portfolio::from_flat(
            "Kai Wealth",
            &[
                AllocationInput {
                    ticker: "JAAA".to_string(),
                    weight: 60.0,
                },
                AllocationInput {
                    ticker: "GLDM".to_string(),
                    weight: 40.0,
                },
            ],
            Some(3.0),
        )
        .validate()
        .expect("valid flat spec");
        assert_eq!(flat.strategies, vec![drift_band(3.0)]);
    }

    #[test]
    fn effective_leaf_allocations_flattens_nested_overlapping_portfolios() {
        let port_b = portfolio("B")
            .ticker("SPY", 60.0)
            .ticker("GLDM", 40.0)
            .strategy(drift_band(3.0))
            .build_raw();
        let port_c = portfolio("C")
            .ticker("GLDM", 60.0)
            .ticker("DBMF", 40.0)
            .strategy(drift_band(3.0))
            .build_raw();
        let validated = portfolio("A")
            .sub(port_b, 50.0)
            .sub(port_c, 50.0)
            .strategy(drift_band(3.0))
            .build();
        let leaf = validated.effective_leaf_allocations();
        let by_ticker: BTreeMap<String, f64> =
            leaf.into_iter().map(|a| (a.ticker, a.weight)).collect();

        assert!((by_ticker["SPY"] - 30.0).abs() < 1e-6);
        assert!((by_ticker["GLDM"] - 50.0).abs() < 1e-6);
        assert!((by_ticker["DBMF"] - 20.0).abs() < 1e-6);
    }

    #[test]
    fn validate_rejects_excessive_nesting_depth() {
        let mut current = Portfolio {
            name: "Leaf".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![],
        };
        for depth in 0..=MAX_PORTFOLIO_DEPTH {
            current = Portfolio {
                name: format!("Level-{depth}"),
                slices: vec![sub_slice(current, 100.0)],
                strategies: vec![],
            };
        }

        let err = current.validate().unwrap_err();
        assert!(matches!(err, BacktestError::Validation(_)));
    }

    #[test]
    fn rebalance_nets_overlapping_trades_across_subportfolios() {
        use crate::strategy::{MarketContext, apply_strategies_recursive};

        // Portfolio A is 50/50 B and C.
        // B: 50% SPY / 50% GLDM (±3% strategy)
        // C: 50% GLDM / 50% DBMF (±3% strategy)
        let port_b = portfolio("B")
            .ticker("SPY", 50.0)
            .ticker("GLDM", 50.0)
            .strategy(drift_band(3.0))
            .build_raw();
        let port_c = portfolio("C")
            .ticker("GLDM", 50.0)
            .ticker("DBMF", 50.0)
            .strategy(drift_band(3.0))
            .build_raw();
        let port_a = portfolio("A")
            .sub(port_b, 50.0)
            .sub(port_c, 50.0)
            .strategy(drift_band(3.0))
            .build();

        let p0 = prices(&[("SPY", 100.0), ("GLDM", 100.0), ("DBMF", 100.0)]);
        let live = Account::from_portfolio(&port_a, 10_000.0, &p0, "2024-01-02").expect("init");

        // Day 2: SPY doubles (+100% -> $5k), GLDM stays $100 ($2.5k each), DBMF drops -50% ($1.25k)
        // Total A = $11,250 -> Target B = $5,625 ($2,812.50 SPY, $2,812.50 GLDM),
        // Target C = $5,625 ($2,812.50 GLDM, $2,812.50 DBMF).
        // Net GLDM target = $5,625 vs current $5,000 -> single netted Buy of $625 GLDM!
        let dates = vec!["2024-01-02".to_string(), "2024-01-03".to_string()];
        let spy = [100.0, 200.0];
        let gldm = [100.0, 100.0];
        let dbmf = [100.0, 50.0];
        let mut slices = BTreeMap::new();
        slices.insert("SPY".to_string(), spy.as_slice());
        slices.insert("GLDM".to_string(), gldm.as_slice());
        slices.insert("DBMF".to_string(), dbmf.as_slice());
        let ctx = MarketContext {
            day_index: 1,
            sim_start_index: 0,
            dates: &dates,
            prices_by_ticker: &slices,
            valuation_prices_by_ticker: &slices,
            risk_free_rate_pct: 0.0,
        };
        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);

        let p1 = prices(&[("SPY", 200.0), ("GLDM", 100.0), ("DBMF", 50.0)]);
        let after = plan
            .execute(&planned, &p1, "2024-01-03")
            .expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");

        let gldm_trades: Vec<&Trade> = trades.iter().filter(|t| t.ticker == "GLDM").collect();
        assert_eq!(gldm_trades.len(), 1, "GLDM should be netted into one trade");
        assert_eq!(gldm_trades[0].side, TradeSide::Buy);
        assert!((gldm_trades[0].dollar_amount - 625.0).abs() < 1e-6);

        let total_buys: f64 = trades
            .iter()
            .filter(|t| t.side == TradeSide::Buy)
            .map(|t| t.dollar_amount)
            .sum();
        let total_sells: f64 = trades
            .iter()
            .filter(|t| t.side == TradeSide::Sell)
            .map(|t| t.dollar_amount)
            .sum();
        assert!((total_buys - total_sells).abs() < 1e-6);
    }

    #[test]
    fn rebalance_rolls_up_child_trigger_even_when_parent_band_not_breached() {
        use crate::strategy::{MarketContext, apply_strategies_recursive};

        let port_b = portfolio("B")
            .ticker("SPY", 50.0)
            .ticker("GLDM", 50.0)
            .strategy(drift_band(3.0))
            .build_raw();
        let port_c = portfolio("C").ticker("DBMF", 100.0).build_raw();
        let port_a = portfolio("A")
            .sub(port_b, 50.0)
            .sub(port_c, 50.0)
            .strategy(drift_band(20.0))
            .build();

        let p0 = prices(&[("SPY", 100.0), ("GLDM", 100.0), ("DBMF", 100.0)]);
        let live = Account::from_portfolio(&port_a, 10_000.0, &p0, "2024-01-02").expect("init");

        let dates = vec!["2024-01-02".to_string(), "2024-01-03".to_string()];
        let spy = [100.0, 120.0];
        let gldm = [100.0, 80.0];
        let dbmf = [100.0, 100.0];
        let mut slices = BTreeMap::new();
        slices.insert("SPY".to_string(), spy.as_slice());
        slices.insert("GLDM".to_string(), gldm.as_slice());
        slices.insert("DBMF".to_string(), dbmf.as_slice());
        let ctx = MarketContext {
            day_index: 1,
            sim_start_index: 0,
            dates: &dates,
            prices_by_ticker: &slices,
            valuation_prices_by_ticker: &slices,
            risk_free_rate_pct: 0.0,
        };
        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);

        let p1 = prices(&[("SPY", 120.0), ("GLDM", 80.0), ("DBMF", 100.0)]);
        let after = plan
            .execute(&planned, &p1, "2024-01-03")
            .expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");

        assert_eq!(trades.len(), 2);
        let spy_trade = trades.iter().find(|t| t.ticker == "SPY").expect("SPY");
        let gldm_trade = trades.iter().find(|t| t.ticker == "GLDM").expect("GLDM");
        assert_eq!(spy_trade.side, TradeSide::Sell);
        assert!((spy_trade.dollar_amount - 500.0).abs() < 1e-6);
        assert_eq!(gldm_trade.side, TradeSide::Buy);
        assert!((gldm_trade.dollar_amount - 500.0).abs() < 1e-6);
    }

    #[test]
    fn buy_and_hold_produces_no_trades_without_strategy_changes() {
        let spec = Portfolio {
            name: "BH".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
            strategies: vec![],
        }
        .validate()
        .expect("valid");

        let p0 = prices(&[("SPY", 100.0), ("GLDM", 100.0)]);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, "2024-01-02").expect("init");

        let p1 = prices(&[("SPY", 180.0), ("GLDM", 70.0)]);
        let after = live.rebalance(&p1, "2024-01-03").expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, "2024-01-03").expect("diff");
        assert!(trades.is_empty());
        assert_eq!(after, live);
    }

    #[test]
    fn rejects_excessive_strategy_count_to_prevent_cpu_amplification() {
        let too_many: Vec<Strategy> = (0..=MAX_PORTFOLIO_STRATEGIES)
            .map(|i| Strategy::DriftBandRebalance {
                name: format!("Drift {i}"),
                threshold_pct: 3.0,
            })
            .collect();
        let spec = Portfolio {
            name: "Spam".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: too_many,
        };
        let err = spec
            .validate()
            .expect_err("must reject excessive strategies");
        assert!(
            err.to_string().contains("at most"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_rejects_excessive_total_node_count() {
        // Depth 2, only 1 unique ticker ("SPY"), <= 20 slices per node, zero strategies —
        // but 10 sub-accounts x 5 leaf wrappers = 50+ total nodes (> MAX_PORTFOLIO_NODES).
        let make_sub = |idx: usize| Portfolio {
            name: format!("Sleeve {idx}"),
            slices: (0..5)
                .map(|j| PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(Portfolio {
                            name: format!("Leaf {idx}-{j}"),
                            slices: vec![ticker_slice("SPY", 100.0)],
                            strategies: vec![],
                        }),
                    },
                    weight: 20.0,
                })
                .collect(),
            strategies: vec![],
        };
        let root = Portfolio {
            name: "Node Bomb".to_string(),
            slices: (0..10)
                .map(|i| PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(make_sub(i)),
                    },
                    weight: 10.0,
                })
                .collect(),
            strategies: vec![],
        };

        let err = root
            .validate()
            .expect_err("must reject portfolio tree exceeding total node limit");
        assert!(err.to_string().contains("nodes"), "unexpected error: {err}");
    }

    #[test]
    fn validate_rejects_duplicate_volatility_strategies_on_same_node() {
        let rp = Strategy::RiskParity {
            name: "RP".to_string(),
            vol_lookback_days: 63,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let dup_rp = Portfolio {
            name: "Dup RP".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("TLT", 50.0)],
            strategies: vec![rp.clone(), rp],
        };
        let err = dup_rp
            .validate()
            .expect_err("must reject duplicate RiskParity strategies on one node");
        assert!(
            err.to_string().contains("at most one"),
            "unexpected error: {err}"
        );

        let vt = Strategy::VolatilityTargeting {
            name: "VT".to_string(),
            target_vol_pct: 12.0,
            vol_lookback_days: 63,
            target_mode: crate::strategy::VolTargetMode::Fixed,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let dup_vt = Portfolio {
            name: "Dup VT".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![vt.clone(), vt],
        };
        let err = dup_vt
            .validate()
            .expect_err("must reject duplicate VolatilityTargeting strategies on one node");
        assert!(
            err.to_string().contains("at most one"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn validate_rejects_excessive_tree_wide_volatility_strategies() {
        let rp = Strategy::RiskParity {
            name: "RP".to_string(),
            vol_lookback_days: 63,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let vt = Strategy::VolatilityTargeting {
            name: "VT".to_string(),
            target_vol_pct: 12.0,
            vol_lookback_days: 63,
            target_mode: crate::strategy::VolTargetMode::Fixed,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        // 4 nested sleeves each with RP + VT = 8 volatility strategies (> MAX_VOL_STRATEGIES = 6)
        let mut node = Portfolio {
            name: "Leaf Sleeve".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("TLT", 50.0)],
            strategies: vec![rp.clone(), vt.clone()],
        };
        for depth in 0..3 {
            node = Portfolio {
                name: format!("Wrapper {depth}"),
                slices: vec![PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(node),
                    },
                    weight: 100.0,
                }],
                strategies: vec![rp.clone(), vt.clone()],
            };
        }
        let err = node
            .validate()
            .expect_err("must reject tree exceeding MAX_VOL_STRATEGIES");
        assert!(
            err.to_string().contains("volatility targeting"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn trend_exposure_summary_uses_equal_weighted_breadth_across_tickers() {
        let acct = Account {
            name: "Risk Parity + Trend".to_string(),
            cash: 0.0,
            cash_target_weight: 0.0,
            strategies: vec![],
            holdings: vec![
                Holding {
                    base_target_weight: 0.87,
                    exposure_scale: 1.0,
                    active_target_weight: 0.87,
                    position: Position::Leaf {
                        ticker: "USFR".to_string(),
                        shares: 87.0,
                    },
                },
                Holding {
                    base_target_weight: 0.05,
                    exposure_scale: 0.0,
                    active_target_weight: 0.0,
                    position: Position::Leaf {
                        ticker: "VT".to_string(),
                        shares: 0.0,
                    },
                },
                Holding {
                    base_target_weight: 0.05,
                    exposure_scale: 0.5,
                    active_target_weight: 0.025,
                    position: Position::Leaf {
                        ticker: "GLDM".to_string(),
                        shares: 0.25,
                    },
                },
                Holding {
                    base_target_weight: 0.03,
                    exposure_scale: 0.0,
                    active_target_weight: 0.0,
                    position: Position::Leaf {
                        ticker: "IBIT".to_string(),
                        shares: 0.0,
                    },
                },
            ],
        };
        let (portfolio_breadth, per_ticker) = acct.trend_exposure_summary();
        // Equal-weighted breadth = (1.0 + 0.0 + 0.5 + 0.0) / 4 = 0.375 (NOT 0.895 dominated by USFR)
        assert!((portfolio_breadth - 0.375).abs() < 1e-6);
        assert!((per_ticker["USFR"] - 1.0).abs() < 1e-6);
        assert!((per_ticker["GLDM"] - 0.5).abs() < 1e-6);
        assert!(per_ticker["VT"].abs() < 1e-6);
        assert!(per_ticker["IBIT"].abs() < 1e-6);
    }
}
