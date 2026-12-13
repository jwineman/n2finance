//! Stateless portfolio strategies (DCA, Dividend Reinvestment, Annual Tax Drag, Risk Parity,
//! Trend Following, Volatility Targeting, Leverage, Drift Band, and Time-Based Rebalancing)
//! partitioned cleanly into account-level [`AccountPolicies`] and phase-ordered [`ActiveStrategy`]
//! daily rules.

mod calendar;
mod rebalance;
mod risk;
#[cfg(test)]
mod tests;
mod trend;

pub use calendar::{
    ActiveRebalanceSchedule, should_trigger_cadence_rebalance, should_trigger_dca,
    should_trigger_time_rebalance,
};
pub(crate) use rebalance::water_fill_slice_deltas;

use crate::backtest::{MIN_REBALANCE_THRESHOLD_PCT, TRADING_DAYS_PER_YEAR};
use crate::error::BacktestError;
use crate::models::TrendRebalanceFreq;
use crate::portfolio::{Account, DayTradePlan, Holding, Position, RebalanceTrigger};
use crate::price_table::{PriceTable, TickerId};
use crate::tax::{LotMethod, TaxDragConfig};
use crate::yahoo_parse::normalize_ticker;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::mem;

/// Maximum allowed lookback window (trading days, ~10 years) for trend strategies.
pub const MAX_LOOKBACK_DAYS: usize = 2520;
/// Maximum allowed rolling lookback window (trading days, ~2 years) for volatility strategies.
pub const MAX_VOL_LOOKBACK_DAYS: usize = 504;
/// Maximum per-period DCA contribution or withdrawal amount.
pub const MAX_DCA_AMOUNT: f64 = 1e9;
/// Maximum interval in calendar days for time-based rebalancing (10 years).
pub const MAX_REBALANCE_INTERVAL_DAYS: u32 = 3650;
/// Minimum rolling lookback window (trading days) for volatility estimation.
pub const MIN_VOL_LOOKBACK_DAYS: usize = 5;
/// Default annualized margin borrowing spread above the risk-free rate (`^IRX + 1.50%`).
pub const DEFAULT_BORROW_SPREAD_PCT: f64 = 1.5;
/// Minimum allowed spread above the risk-free rate for floating margin borrowing (`0%`).
pub const MIN_BORROW_SPREAD_PCT: f64 = 0.0;
/// Maximum allowed spread above the risk-free rate for floating margin borrowing (`50%`).
pub const MAX_BORROW_SPREAD_PCT: f64 = 50.0;
/// Minimum allowed fixed annualized margin borrowing rate (`0%`).
pub const MIN_FIXED_BORROW_RATE_PCT: f64 = 0.0;
/// Maximum allowed fixed annualized margin borrowing rate (`50%`).
pub const MAX_FIXED_BORROW_RATE_PCT: f64 = 50.0;
/// Minimum allowed target or max leverage multiplier (`1.0x` = unlevered).
pub const MIN_LEVERAGE_RATIO: f64 = 1.0;
/// Maximum allowed target or max leverage multiplier (`5.0x`).
pub const MAX_LEVERAGE_RATIO: f64 = 5.0;
/// Maximum allowed fixed margin debt amount (`$1B`).
pub const MAX_DEBT_AMOUNT: f64 = 1e9;
/// Minimum allowed annual tax rate percentage (`0%`).
pub const MIN_TAX_RATE_PCT: f64 = 0.0;
/// Maximum allowed annual tax rate percentage (`100%`).
pub const MAX_TAX_RATE_PCT: f64 = 100.0;

pub(super) const WEIGHT_EPSILON: f64 = 1e-9;
pub(super) const DRIFT_TIE_EPSILON: f64 = 1e-12;
pub(super) const MIN_ANNUALIZED_VOL_EPSILON: f64 = 1e-6;

/// Direction of a scheduled DCA cashflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CashFlowDirection {
    Contribute,
    Withdraw,
}

/// Cadence for scheduled DCA contributions or withdrawals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DcaFrequency {
    Weekly,
    Biweekly,
    Monthly,
    Quarterly,
}

/// Calendar cadence for periodic time-based rebalancing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RebalanceCadence {
    Daily,
    Monthly,
    Quarterly,
    Yearly,
}

/// Declarative schedule for [`Strategy::TimeBasedRebalance`]: either a calendar cadence or a
/// fixed day-interval anchored to `start_date`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RebalanceSchedule {
    Calendar {
        cadence: RebalanceCadence,
    },
    Interval {
        start_date: String,
        interval_days: u32,
    },
}

/// Policy governing how cash dividends are reinvested across an [`Account`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DividendPolicy {
    /// Pool cash dividends and deploy into the most underweight active slices (reduces turnover).
    #[default]
    WaterFill,
    /// Reinvest each asset's dividends directly back into additional shares of the same asset.
    Drip,
}

/// How [`Strategy::VolatilityTargeting`] computes its effective annualized target volatility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum VolTargetMode {
    /// Scale target volatility proportionally to equal-weighted portfolio trend breadth.
    #[default]
    BreadthScaled,
    /// Maintain a constant annualized target volatility regardless of trend breadth.
    Fixed,
}

/// Annualized margin financing cost charged daily on negative cash balances.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BorrowRate {
    /// Floating margin rate: daily risk-free rate (`^IRX` or fixed RF) plus `spread_pct` (e.g. `1.5` = +1.50%).
    RiskFreePlusSpread { spread_pct: f64 },
    /// Constant annualized margin rate in percentage points (e.g. `6.5` = 6.50%/yr).
    Fixed { rate_pct: f64 },
}

impl Default for BorrowRate {
    fn default() -> Self {
        Self::RiskFreePlusSpread {
            spread_pct: DEFAULT_BORROW_SPREAD_PCT,
        }
    }
}

impl BorrowRate {
    /// Converts this annualized financing specification into a per-trading-day decimal interest rate.
    #[must_use]
    pub fn daily_rate(self, daily_rf_rate: f64) -> f64 {
        match self {
            Self::RiskFreePlusSpread { spread_pct } => {
                (daily_rf_rate + (spread_pct / 100.0) / TRADING_DAYS_PER_YEAR).max(0.0)
            }
            Self::Fixed { rate_pct } => ((rate_pct / 100.0) / TRADING_DAYS_PER_YEAR).max(0.0),
        }
    }

    fn validate(self, strategy_name: &str) -> Result<Self, BacktestError> {
        match self {
            Self::RiskFreePlusSpread { spread_pct } => {
                if !spread_pct.is_finite()
                    || !(MIN_BORROW_SPREAD_PCT..=MAX_BORROW_SPREAD_PCT).contains(&spread_pct)
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{strategy_name}': borrow spread must be between {MIN_BORROW_SPREAD_PCT}% and {MAX_BORROW_SPREAD_PCT}%."
                    )));
                }
                Ok(Self::RiskFreePlusSpread { spread_pct })
            }
            Self::Fixed { rate_pct } => {
                if !rate_pct.is_finite()
                    || !(MIN_FIXED_BORROW_RATE_PCT..=MAX_FIXED_BORROW_RATE_PCT).contains(&rate_pct)
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{strategy_name}': fixed borrow rate must be between {MIN_FIXED_BORROW_RATE_PCT}% and {MAX_FIXED_BORROW_RATE_PCT}%."
                    )));
                }
                Ok(Self::Fixed { rate_pct })
            }
        }
    }
}

/// Cadence for checking and resetting [`LeverageMode::FixedRatio`] or [`LeverageMode::FixedDebt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum LeverageCheckFreq {
    Daily,
    Weekly,
    #[default]
    Monthly,
    Quarterly,
}

/// Declarative leverage mode for [`Strategy::Leverage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LeverageMode {
    FixedRatio {
        target_leverage: f64,
        #[serde(default)]
        check_frequency: LeverageCheckFreq,
    },
    FixedDebt {
        debt_amount: f64,
        #[serde(default)]
        check_frequency: LeverageCheckFreq,
    },
    MaxLeverage {
        max_leverage: f64,
    },
}

/// Passive margin financing and leverage ceiling policy extracted from [`Strategy::Leverage`] once
/// at [`Account`] initialization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarginPolicy {
    /// Maximum gross exposure allowed for volatility targeting (`1.0` = unlevered by default).
    pub max_leverage: f64,
    /// Optional explicit borrow rate override attached directly to this account node.
    pub borrow_rate: Option<BorrowRate>,
}

impl Default for MarginPolicy {
    fn default() -> Self {
        Self {
            max_leverage: 1.0,
            borrow_rate: None,
        }
    }
}

/// Declarative account-level policies (dividend routing, annual tax drag, margin financing/cap)
/// evaluated directly by [`Account`] and the backtest harness rather than as no-op daily strategies.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountPolicies {
    pub dividend: Option<DividendPolicy>,
    pub tax_drag: Option<TaxDragConfig>,
    pub margin: MarginPolicy,
}

/// Read-only market data slice passed to stateless strategies for deterministic evaluation.
#[derive(Debug, Clone, Copy)]
pub struct MarketContext<'a> {
    pub day_index: usize,
    pub sim_start_index: usize,
    pub dates: &'a [NaiveDate],
    pub prices: &'a PriceTable,
}

impl MarketContext<'_> {
    /// Returns the number of trading days elapsed since the start of the active simulation window.
    #[must_use]
    pub fn sim_day_offset(&self) -> usize {
        self.day_index.saturating_sub(self.sim_start_index)
    }

    /// Returns the total-return closing price of a leaf (`O(1)` when `id` is `Some`).
    #[must_use]
    pub fn price_at_leaf(
        &self,
        id: Option<TickerId>,
        ticker: &str,
        day_index: usize,
    ) -> Option<f64> {
        let resolved = id.or_else(|| self.prices.id(ticker))?;
        self.prices.total_return_at(resolved, day_index)
    }

    /// Returns the total-return closing price of `ticker` on `day_index`, if available and positive.
    #[must_use]
    pub fn price_at(&self, ticker: &str, day_index: usize) -> Option<f64> {
        self.price_at_leaf(None, ticker, day_index)
    }

    /// Returns the split-adjusted ex-dividend valuation price of a leaf (`O(1)` when `id` is `Some`).
    #[must_use]
    pub fn valuation_price_at_leaf(
        &self,
        id: Option<TickerId>,
        ticker: &str,
        day_index: usize,
    ) -> Option<f64> {
        let resolved = id.or_else(|| self.prices.id(ticker))?;
        self.prices.valuation_at(resolved, day_index)
    }

    /// Returns the total-return price series slice for a leaf (`O(1)` when `id` is `Some`).
    #[must_use]
    pub fn total_return_series(&self, id: Option<TickerId>, ticker: &str) -> Option<&[f64]> {
        let resolved = id.or_else(|| self.prices.id(ticker))?;
        self.prices.total_return_series(resolved)
    }

    /// Computes market value of a single direct `holding` at the current `day_index`.
    #[must_use]
    pub fn holding_value(&self, holding: &Holding) -> f64 {
        match &holding.position {
            Position::Leaf { id, ticker, shares } => {
                self.valuation_price_at_leaf(*id, ticker, self.day_index)
                    .unwrap_or(0.0)
                    * shares
            }
            Position::SubAccount(sub) => self.portfolio_value(sub),
        }
    }

    /// Computes total market value of `portfolio` at the current `day_index`.
    #[must_use]
    pub fn portfolio_value(&self, portfolio: &Account) -> f64 {
        let mut total = portfolio.cash;
        for holding in &portfolio.holdings {
            total += self.holding_value(holding);
        }
        total
    }
}

/// Canonical execution phase for stateless strategies on an [`Account`] node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StrategyPhase {
    CashFlow,
    BaseAllocation,
    SignalOverlay,
    RiskScaling,
    RebalanceCheck,
}

/// Discriminant tag for a [`Strategy`] emitted in response metadata so UI consumers never need to
/// regex-parse human-readable strategy display names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    TrendFollowing,
    Dca,
    DriftBandRebalance,
    TimeBasedRebalance,
    RiskParity,
    VolatilityTargeting,
    Leverage,
    DividendReinvestment,
    TaxDrag,
}

/// Wire-serializable specification for a reusable strategy or account policy attached to a
/// [`crate::portfolio::Portfolio`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Strategy {
    TrendFollowing {
        name: String,
        fast_lookback_days: usize,
        slow_lookback_days: usize,
        check_frequency: TrendRebalanceFreq,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts-export", ts(optional = nullable))]
        cash_ticker: Option<String>,
    },
    Dca {
        name: String,
        direction: CashFlowDirection,
        amount: f64,
        frequency: DcaFrequency,
    },
    DriftBandRebalance {
        name: String,
        threshold_pct: f64,
    },
    TimeBasedRebalance {
        name: String,
        schedule: RebalanceSchedule,
    },
    RiskParity {
        name: String,
        vol_lookback_days: usize,
        check_frequency: TrendRebalanceFreq,
    },
    VolatilityTargeting {
        name: String,
        target_vol_pct: f64,
        vol_lookback_days: usize,
        #[serde(default)]
        target_mode: VolTargetMode,
        check_frequency: TrendRebalanceFreq,
    },
    Leverage {
        #[serde(default)]
        name: String,
        mode: LeverageMode,
        #[serde(default)]
        borrow_rate: BorrowRate,
    },
    DividendReinvestment {
        #[serde(default)]
        name: String,
        #[serde(default, alias = "mode")]
        policy: DividendPolicy,
    },
    TaxDrag {
        #[serde(default)]
        name: String,
        #[serde(default)]
        lot_method: LotMethod,
        short_term_rate_pct: f64,
        long_term_rate_pct: f64,
        dividend_rate_pct: f64,
    },
}

/// Compiled, phase-ordered daily strategy containing **only** variants that execute in the daily
/// simulation loop (account-level policies live separately in [`AccountPolicies`], eliminating
/// every no-op match arm and per-day string/date parse).
#[derive(Debug, Clone, PartialEq)]
pub enum ActiveStrategy {
    TrendFollowing {
        name: String,
        fast_lookback_days: usize,
        slow_lookback_days: usize,
        check_frequency: TrendRebalanceFreq,
        cash_ticker: Option<String>,
        cash_ticker_id: Option<TickerId>,
    },
    Dca {
        name: String,
        direction: CashFlowDirection,
        amount: f64,
        frequency: DcaFrequency,
    },
    DriftBandRebalance {
        name: String,
        threshold_pct: f64,
    },
    TimeBasedRebalance {
        name: String,
        schedule: ActiveRebalanceSchedule,
    },
    RiskParity {
        name: String,
        vol_lookback_days: usize,
        check_frequency: TrendRebalanceFreq,
    },
    VolatilityTargeting {
        name: String,
        target_vol_pct: f64,
        vol_lookback_days: usize,
        target_mode: VolTargetMode,
        check_frequency: TrendRebalanceFreq,
    },
    FixedRatioLeverage {
        name: String,
        target_leverage: f64,
        check_frequency: LeverageCheckFreq,
    },
    FixedDebtLeverage {
        name: String,
        debt_amount: f64,
        check_frequency: LeverageCheckFreq,
    },
}

impl ActiveStrategy {
    /// Returns the canonical execution phase for this active daily strategy.
    #[must_use]
    pub const fn phase(&self) -> StrategyPhase {
        match self {
            Self::Dca { .. } => StrategyPhase::CashFlow,
            Self::RiskParity { .. } => StrategyPhase::BaseAllocation,
            Self::TrendFollowing { .. } => StrategyPhase::SignalOverlay,
            Self::VolatilityTargeting { .. }
            | Self::FixedRatioLeverage { .. }
            | Self::FixedDebtLeverage { .. } => StrategyPhase::RiskScaling,
            Self::DriftBandRebalance { .. } | Self::TimeBasedRebalance { .. } => {
                StrategyPhase::RebalanceCheck
            }
        }
    }

    /// Applies this active strategy to `(account, plan)` for the current trading day.
    ///
    /// Every variant performs real daily work; passive account policies (`DividendPolicy`,
    /// `TaxDragConfig`, `MarginPolicy`) are never represented here.
    pub fn apply(
        &self,
        account: Account,
        plan: DayTradePlan,
        ctx: &MarketContext<'_>,
    ) -> (Account, DayTradePlan) {
        match self {
            Self::TrendFollowing {
                name,
                fast_lookback_days,
                slow_lookback_days,
                check_frequency,
                cash_ticker,
                cash_ticker_id,
            } => trend::apply_trend_following(
                account,
                plan,
                ctx,
                name,
                *fast_lookback_days,
                *slow_lookback_days,
                *check_frequency,
                cash_ticker.as_deref(),
                *cash_ticker_id,
            ),
            Self::Dca {
                direction,
                amount,
                frequency,
                ..
            } => rebalance::apply_dca(account, plan, ctx, *direction, *amount, *frequency),
            Self::DriftBandRebalance { threshold_pct, .. } => {
                rebalance::apply_drift_band_rebalance(account, plan, ctx, *threshold_pct)
            }
            Self::TimeBasedRebalance { name, schedule } => {
                rebalance::apply_time_based_rebalance(account, plan, ctx, name, *schedule)
            }
            Self::RiskParity {
                name,
                vol_lookback_days,
                check_frequency,
            } => risk::apply_risk_parity(
                account,
                plan,
                ctx,
                name,
                *vol_lookback_days,
                *check_frequency,
            ),
            Self::VolatilityTargeting {
                name,
                target_vol_pct,
                vol_lookback_days,
                target_mode,
                check_frequency,
            } => {
                let max_leverage = account.policies.margin.max_leverage;
                risk::apply_volatility_targeting(
                    account,
                    plan,
                    ctx,
                    name,
                    *target_vol_pct,
                    *vol_lookback_days,
                    max_leverage,
                    *target_mode,
                    *check_frequency,
                )
            }
            Self::FixedRatioLeverage {
                name,
                target_leverage,
                check_frequency,
            } => risk::apply_fixed_ratio_leverage(
                account,
                plan,
                ctx,
                name,
                *target_leverage,
                *check_frequency,
            ),
            Self::FixedDebtLeverage {
                name,
                debt_amount,
                check_frequency,
            } => risk::apply_fixed_debt_leverage(
                account,
                plan,
                ctx,
                name,
                *debt_amount,
                *check_frequency,
            ),
        }
    }
}

/// Partitions wire [`Strategy`] specs into passive [`AccountPolicies`] and phase-ordered
/// [`ActiveStrategy`] daily rules (pre-parsing interval dates and interning trend cash tickers).
#[must_use]
pub fn partition_strategies(
    strategies: &[Strategy],
    table: Option<&PriceTable>,
) -> (AccountPolicies, Vec<ActiveStrategy>) {
    let mut policies = AccountPolicies::default();
    let mut active = Vec::with_capacity(strategies.len());

    for strategy in strategies {
        match strategy {
            Strategy::DividendReinvestment { policy, .. } => {
                policies.dividend = Some(*policy);
            }
            Strategy::TaxDrag {
                name,
                lot_method,
                short_term_rate_pct,
                long_term_rate_pct,
                dividend_rate_pct,
            } => {
                policies.tax_drag = Some(TaxDragConfig {
                    name: name.clone(),
                    lot_method: *lot_method,
                    short_term_rate_pct: *short_term_rate_pct,
                    long_term_rate_pct: *long_term_rate_pct,
                    dividend_rate_pct: *dividend_rate_pct,
                });
            }
            Strategy::Leverage {
                name,
                mode,
                borrow_rate,
            } => {
                policies.margin.borrow_rate = Some(*borrow_rate);
                match mode {
                    LeverageMode::MaxLeverage { max_leverage } => {
                        policies.margin.max_leverage = *max_leverage;
                    }
                    LeverageMode::FixedRatio {
                        target_leverage,
                        check_frequency,
                    } => {
                        active.push(ActiveStrategy::FixedRatioLeverage {
                            name: name.clone(),
                            target_leverage: *target_leverage,
                            check_frequency: *check_frequency,
                        });
                    }
                    LeverageMode::FixedDebt {
                        debt_amount,
                        check_frequency,
                    } => {
                        active.push(ActiveStrategy::FixedDebtLeverage {
                            name: name.clone(),
                            debt_amount: *debt_amount,
                            check_frequency: *check_frequency,
                        });
                    }
                }
            }
            Strategy::TrendFollowing {
                name,
                fast_lookback_days,
                slow_lookback_days,
                check_frequency,
                cash_ticker,
            } => {
                let cash_ticker_id = cash_ticker
                    .as_deref()
                    .and_then(|sym| table.and_then(|t| t.id(sym)));
                active.push(ActiveStrategy::TrendFollowing {
                    name: name.clone(),
                    fast_lookback_days: *fast_lookback_days,
                    slow_lookback_days: *slow_lookback_days,
                    check_frequency: *check_frequency,
                    cash_ticker: cash_ticker.clone(),
                    cash_ticker_id,
                });
            }
            Strategy::Dca {
                name,
                direction,
                amount,
                frequency,
            } => {
                active.push(ActiveStrategy::Dca {
                    name: name.clone(),
                    direction: *direction,
                    amount: *amount,
                    frequency: *frequency,
                });
            }
            Strategy::DriftBandRebalance {
                name,
                threshold_pct,
            } => {
                active.push(ActiveStrategy::DriftBandRebalance {
                    name: name.clone(),
                    threshold_pct: *threshold_pct,
                });
            }
            Strategy::TimeBasedRebalance { name, schedule } => {
                let compiled_schedule = match schedule {
                    RebalanceSchedule::Calendar { cadence } => {
                        Some(ActiveRebalanceSchedule::Calendar { cadence: *cadence })
                    }
                    RebalanceSchedule::Interval {
                        start_date,
                        interval_days,
                    } => NaiveDate::parse_from_str(start_date.trim(), "%Y-%m-%d")
                        .ok()
                        .map(|anchor| ActiveRebalanceSchedule::Interval {
                            anchor,
                            interval_days: *interval_days,
                        }),
                };
                if let Some(schedule) = compiled_schedule {
                    active.push(ActiveStrategy::TimeBasedRebalance {
                        name: name.clone(),
                        schedule,
                    });
                }
            }
            Strategy::RiskParity {
                name,
                vol_lookback_days,
                check_frequency,
            } => {
                active.push(ActiveStrategy::RiskParity {
                    name: name.clone(),
                    vol_lookback_days: *vol_lookback_days,
                    check_frequency: *check_frequency,
                });
            }
            Strategy::VolatilityTargeting {
                name,
                target_vol_pct,
                vol_lookback_days,
                target_mode,
                check_frequency,
            } => {
                active.push(ActiveStrategy::VolatilityTargeting {
                    name: name.clone(),
                    target_vol_pct: *target_vol_pct,
                    vol_lookback_days: *vol_lookback_days,
                    target_mode: *target_mode,
                    check_frequency: *check_frequency,
                });
            }
        }
    }

    active.sort_by_key(ActiveStrategy::phase);
    (policies, active)
}

impl Strategy {
    /// Returns the structured [`StrategyKind`] discriminant for this strategy.
    #[must_use]
    pub const fn kind(&self) -> StrategyKind {
        match self {
            Self::TrendFollowing { .. } => StrategyKind::TrendFollowing,
            Self::Dca { .. } => StrategyKind::Dca,
            Self::DriftBandRebalance { .. } => StrategyKind::DriftBandRebalance,
            Self::TimeBasedRebalance { .. } => StrategyKind::TimeBasedRebalance,
            Self::RiskParity { .. } => StrategyKind::RiskParity,
            Self::VolatilityTargeting { .. } => StrategyKind::VolatilityTargeting,
            Self::Leverage { .. } => StrategyKind::Leverage,
            Self::DividendReinvestment { .. } => StrategyKind::DividendReinvestment,
            Self::TaxDrag { .. } => StrategyKind::TaxDrag,
        }
    }

    /// Returns the human-readable strategy name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::TrendFollowing { name, .. }
            | Self::Dca { name, .. }
            | Self::DriftBandRebalance { name, .. }
            | Self::TimeBasedRebalance { name, .. }
            | Self::RiskParity { name, .. }
            | Self::VolatilityTargeting { name, .. }
            | Self::Leverage { name, .. }
            | Self::DividendReinvestment { name, .. }
            | Self::TaxDrag { name, .. } => name,
        }
    }

    /// Returns the canonical execution phase for this strategy.
    #[must_use]
    pub const fn phase(&self) -> StrategyPhase {
        match self {
            Self::Dca { .. } | Self::DividendReinvestment { .. } | Self::TaxDrag { .. } => {
                StrategyPhase::CashFlow
            }
            Self::RiskParity { .. } => StrategyPhase::BaseAllocation,
            Self::TrendFollowing { .. } => StrategyPhase::SignalOverlay,
            Self::VolatilityTargeting { .. } | Self::Leverage { .. } => StrategyPhase::RiskScaling,
            Self::DriftBandRebalance { .. } | Self::TimeBasedRebalance { .. } => {
                StrategyPhase::RebalanceCheck
            }
        }
    }

    /// Validates strategy parameters and returns a normalized copy.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::Validation`] or [`BacktestError::Ticker`] if invalid.
    pub fn validate(&self) -> Result<Self, BacktestError> {
        match self {
            Self::TrendFollowing {
                name,
                fast_lookback_days,
                slow_lookback_days,
                check_frequency,
                cash_ticker,
            } => {
                let clean_name = sanitize_strategy_name(name, "Trend Following");
                if *fast_lookback_days == 0 || *slow_lookback_days == 0 {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': lookback windows must be at least 1 trading day."
                    )));
                }
                if *fast_lookback_days >= *slow_lookback_days {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': fast lookback ({fast_lookback_days}d) must be shorter than slow lookback ({slow_lookback_days}d)."
                    )));
                }
                if *slow_lookback_days > MAX_LOOKBACK_DAYS {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': slow lookback must not exceed {MAX_LOOKBACK_DAYS} trading days."
                    )));
                }
                let normalized_cash = match cash_ticker.as_deref().map(str::trim) {
                    Some(raw) if !raw.is_empty() => Some(normalize_ticker(raw)?),
                    _ => None,
                };
                Ok(Self::TrendFollowing {
                    name: clean_name,
                    fast_lookback_days: *fast_lookback_days,
                    slow_lookback_days: *slow_lookback_days,
                    check_frequency: *check_frequency,
                    cash_ticker: normalized_cash,
                })
            }
            Self::Dca {
                name,
                direction,
                amount,
                frequency,
            } => {
                let clean_name = sanitize_strategy_name(name, "DCA");
                if !amount.is_finite() || *amount <= 0.0 || *amount > MAX_DCA_AMOUNT {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': DCA amount must be greater than $0 and at most $1B."
                    )));
                }
                Ok(Self::Dca {
                    name: clean_name,
                    direction: *direction,
                    amount: *amount,
                    frequency: *frequency,
                })
            }
            Self::DriftBandRebalance {
                name,
                threshold_pct,
            } => {
                let clean_name = sanitize_strategy_name(name, "Drift Band Rebalance");
                if !threshold_pct.is_finite()
                    || *threshold_pct < MIN_REBALANCE_THRESHOLD_PCT
                    || *threshold_pct >= 100.0
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': drift threshold must be between {MIN_REBALANCE_THRESHOLD_PCT}% and 100%."
                    )));
                }
                Ok(Self::DriftBandRebalance {
                    name: clean_name,
                    threshold_pct: *threshold_pct,
                })
            }
            Self::TimeBasedRebalance { name, schedule } => {
                let clean_name = sanitize_strategy_name(name, "Time-Based Rebalance");
                let validated_schedule = match schedule {
                    RebalanceSchedule::Calendar { cadence } => {
                        RebalanceSchedule::Calendar { cadence: *cadence }
                    }
                    RebalanceSchedule::Interval {
                        start_date,
                        interval_days,
                    } => {
                        let trimmed_date = start_date.trim();
                        let parsed =
                            NaiveDate::parse_from_str(trimmed_date, "%Y-%m-%d").map_err(|_| {
                                BacktestError::InvalidDate {
                                    field: "start_date",
                                    value: trimmed_date.to_string(),
                                }
                            })?;
                        if *interval_days == 0 || *interval_days > MAX_REBALANCE_INTERVAL_DAYS {
                            return Err(BacktestError::Validation(format!(
                                "Strategy '{clean_name}': interval must be between 1 and {MAX_REBALANCE_INTERVAL_DAYS} days."
                            )));
                        }
                        RebalanceSchedule::Interval {
                            start_date: parsed.format("%Y-%m-%d").to_string(),
                            interval_days: *interval_days,
                        }
                    }
                };
                Ok(Self::TimeBasedRebalance {
                    name: clean_name,
                    schedule: validated_schedule,
                })
            }
            Self::RiskParity {
                name,
                vol_lookback_days,
                check_frequency,
            } => {
                let clean_name = sanitize_strategy_name(name, "Risk Parity");
                if *vol_lookback_days < MIN_VOL_LOOKBACK_DAYS
                    || *vol_lookback_days > MAX_VOL_LOOKBACK_DAYS
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': volatility lookback must be between {MIN_VOL_LOOKBACK_DAYS} and {MAX_VOL_LOOKBACK_DAYS} trading days."
                    )));
                }
                Ok(Self::RiskParity {
                    name: clean_name,
                    vol_lookback_days: *vol_lookback_days,
                    check_frequency: *check_frequency,
                })
            }
            Self::VolatilityTargeting {
                name,
                target_vol_pct,
                vol_lookback_days,
                target_mode,
                check_frequency,
            } => {
                let clean_name = sanitize_strategy_name(name, "Volatility Targeting");
                if !target_vol_pct.is_finite() || *target_vol_pct <= 0.0 || *target_vol_pct > 100.0
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': target volatility must be between 0% and 100%."
                    )));
                }
                if *vol_lookback_days < MIN_VOL_LOOKBACK_DAYS
                    || *vol_lookback_days > MAX_VOL_LOOKBACK_DAYS
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': volatility lookback must be between {MIN_VOL_LOOKBACK_DAYS} and {MAX_VOL_LOOKBACK_DAYS} trading days."
                    )));
                }
                Ok(Self::VolatilityTargeting {
                    name: clean_name,
                    target_vol_pct: *target_vol_pct,
                    vol_lookback_days: *vol_lookback_days,
                    target_mode: *target_mode,
                    check_frequency: *check_frequency,
                })
            }
            Self::Leverage {
                name,
                mode,
                borrow_rate,
            } => {
                let fallback = match mode {
                    LeverageMode::FixedRatio { .. } => "Fixed Leverage",
                    LeverageMode::FixedDebt { .. } => "Fixed Debt",
                    LeverageMode::MaxLeverage { .. } => "Max Leverage",
                };
                let clean_name = sanitize_strategy_name(name, fallback);
                let valid_borrow = borrow_rate.validate(&clean_name)?;
                let valid_mode = match mode {
                    LeverageMode::FixedRatio {
                        target_leverage,
                        check_frequency,
                    } => {
                        if !target_leverage.is_finite()
                            || !(MIN_LEVERAGE_RATIO..=MAX_LEVERAGE_RATIO).contains(target_leverage)
                        {
                            return Err(BacktestError::Validation(format!(
                                "Strategy '{clean_name}': target leverage must be between {MIN_LEVERAGE_RATIO}x and {MAX_LEVERAGE_RATIO}x."
                            )));
                        }
                        LeverageMode::FixedRatio {
                            target_leverage: *target_leverage,
                            check_frequency: *check_frequency,
                        }
                    }
                    LeverageMode::FixedDebt {
                        debt_amount,
                        check_frequency,
                    } => {
                        if !debt_amount.is_finite()
                            || *debt_amount <= 0.0
                            || *debt_amount > MAX_DEBT_AMOUNT
                        {
                            return Err(BacktestError::Validation(format!(
                                "Strategy '{clean_name}': debt amount must be greater than $0 and at most $1B."
                            )));
                        }
                        LeverageMode::FixedDebt {
                            debt_amount: *debt_amount,
                            check_frequency: *check_frequency,
                        }
                    }
                    LeverageMode::MaxLeverage { max_leverage } => {
                        if !max_leverage.is_finite()
                            || !(MIN_LEVERAGE_RATIO..=MAX_LEVERAGE_RATIO).contains(max_leverage)
                        {
                            return Err(BacktestError::Validation(format!(
                                "Strategy '{clean_name}': max leverage must be between {MIN_LEVERAGE_RATIO}x and {MAX_LEVERAGE_RATIO}x."
                            )));
                        }
                        LeverageMode::MaxLeverage {
                            max_leverage: *max_leverage,
                        }
                    }
                };
                Ok(Self::Leverage {
                    name: clean_name,
                    mode: valid_mode,
                    borrow_rate: valid_borrow,
                })
            }
            Self::DividendReinvestment { name, policy } => {
                let fallback = match policy {
                    DividendPolicy::WaterFill => "Dividend Reinvestment (Water-Fill)",
                    DividendPolicy::Drip => "Dividend Reinvestment (DRIP)",
                };
                let clean_name = sanitize_strategy_name(name, fallback);
                Ok(Self::DividendReinvestment {
                    name: clean_name,
                    policy: *policy,
                })
            }
            Self::TaxDrag {
                name,
                lot_method,
                short_term_rate_pct,
                long_term_rate_pct,
                dividend_rate_pct,
            } => {
                let method_label = match lot_method {
                    LotMethod::Fifo => "FIFO",
                    LotMethod::Hifo => "HIFO",
                };
                let fallback = format!(
                    "Tax Drag ({method_label} {short_term_rate_pct}/{long_term_rate_pct}/{dividend_rate_pct}%)"
                );
                let clean_name = sanitize_strategy_name(name, &fallback);
                for (label, rate) in [
                    ("short-term tax rate", *short_term_rate_pct),
                    ("long-term tax rate", *long_term_rate_pct),
                    ("dividend tax rate", *dividend_rate_pct),
                ] {
                    if !rate.is_finite() || !(MIN_TAX_RATE_PCT..=MAX_TAX_RATE_PCT).contains(&rate) {
                        return Err(BacktestError::Validation(format!(
                            "Strategy '{clean_name}': {label} must be between {MIN_TAX_RATE_PCT}% and {MAX_TAX_RATE_PCT}%."
                        )));
                    }
                }
                Ok(Self::TaxDrag {
                    name: clean_name,
                    lot_method: *lot_method,
                    short_term_rate_pct: *short_term_rate_pct,
                    long_term_rate_pct: *long_term_rate_pct,
                    dividend_rate_pct: *dividend_rate_pct,
                })
            }
        }
    }

    /// Returns any extra market ticker required by this strategy (e.g. a trend cash-parking ETF).
    #[must_use]
    pub fn extra_ticker(&self) -> Option<&str> {
        match self {
            Self::TrendFollowing { cash_ticker, .. } => cash_ticker.as_deref(),
            Self::Dca { .. }
            | Self::DriftBandRebalance { .. }
            | Self::TimeBasedRebalance { .. }
            | Self::RiskParity { .. }
            | Self::VolatilityTargeting { .. }
            | Self::Leverage { .. }
            | Self::DividendReinvestment { .. }
            | Self::TaxDrag { .. } => None,
        }
    }

    /// Compiles and applies a single wire [`Strategy`] directly (convenience helper for tests;
    /// production simulations execute pre-compiled [`ActiveStrategy`] slices).
    pub fn apply(
        &self,
        account: Account,
        plan: DayTradePlan,
        ctx: &MarketContext<'_>,
    ) -> (Account, DayTradePlan) {
        let (_, active) = partition_strategies(std::slice::from_ref(self), Some(ctx.prices));
        active
            .into_iter()
            .fold((account, plan), |(acc, p), strat| strat.apply(acc, p, ctx))
    }
}

fn sanitize_strategy_name(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

/// Applies attached [`ActiveStrategy`] rules recursively across an [`Account`] tree (children
/// first, then parent), returning the updated [`Account`] paired with its ephemeral daily
/// [`DayTradePlan`].
pub fn apply_strategies_recursive(
    mut account: Account,
    ctx: &MarketContext<'_>,
) -> (Account, DayTradePlan) {
    let mut child_plans = Vec::with_capacity(account.holdings.len());
    let mut revived_triggers: Vec<RebalanceTrigger> = Vec::new();
    for holding in &mut account.holdings {
        if let Position::SubAccount(sub) = &mut holding.position {
            let owned_sub = mem::take(sub.as_mut());
            let (child_account, child_plan) = apply_strategies_recursive(owned_sub, ctx);
            **sub = child_account;

            if holding.active_target_weight <= WEIGHT_EPSILON
                && holding.base_target_weight > 0.0
                && holding.exposure_scale > 0.0
                && sub.effective_exposure() > WEIGHT_EPSILON
            {
                holding.active_target_weight = holding.base_target_weight * holding.exposure_scale;
                let trigger = match &child_plan.action {
                    Some(crate::portfolio::Action::Rebalance(triggers)) => triggers
                        .first()
                        .cloned()
                        .unwrap_or_else(|| RebalanceTrigger::Signal {
                            strategy: sub.name.clone(),
                        }),
                    _ => RebalanceTrigger::Signal {
                        strategy: sub.name.clone(),
                    },
                };
                revived_triggers.push(trigger);
            }

            child_plans.push(Some(child_plan));
        } else {
            child_plans.push(None);
        }
    }

    if !revived_triggers.is_empty() {
        let gross_active: f64 = account
            .holdings
            .iter()
            .filter(|h| h.base_target_weight > 0.0)
            .map(|h| h.active_target_weight)
            .sum();
        risk::assign_residual_cash(&mut account, gross_active);
    }

    let strategies = mem::take(&mut account.strategies);
    let mut plan = DayTradePlan {
        action: None,
        cash_flow: 0.0,
        child_plans,
    };
    for trigger in revived_triggers {
        plan.request_rebalance(trigger);
    }
    for strategy in &strategies {
        (account, plan) = strategy.apply(account, plan, ctx);
    }
    account.strategies = strategies;
    (account, plan)
}
