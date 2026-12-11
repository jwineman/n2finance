//! Stateless portfolio strategy trait and built-in Trend Following and DCA strategies.

use crate::backtest::{MIN_REBALANCE_THRESHOLD_PCT, TRADING_DAYS_PER_YEAR};
use crate::error::BacktestError;
use crate::models::TrendRebalanceFreq;
use crate::portfolio::{
    Account, DOLLAR_EPSILON, DayTradePlan, Holding, Position, REPORTABLE_DOLLAR_EPSILON,
    RebalanceTrigger, ZERO_DENOMINATOR_EPSILON,
};
use crate::tax::LotMethod;
use crate::yahoo_parse::normalize_ticker;
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
/// Default annualized margin borrowing spread above the risk-free rate (`^IRX + 1.50%`),
/// matching typical retail institutional-style margin tiers (e.g. Interactive Brokers).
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

/// "Close enough to zero" for portfolio target weights (one billionth of the portfolio).
///
/// Decimal math leaves tiny rounding leftovers (for example, splitting 100% into thirds), so
/// checking whether a weight changed by more than `WEIGHT_EPSILON` avoids firing fake rebalances
/// when nothing really moved.
const WEIGHT_EPSILON: f64 = 1e-9;

/// Tiny tie-breaker margin (one trillionth) used when comparing which holding drifted farthest
/// from its target weight so decimal rounding noise does not flip ties at random.
const DRIFT_TIE_EPSILON: f64 = 1e-12;

/// Minimum non-zero annualized volatility (0.0001%) required before Volatility Targeting scales
/// exposure up or down — below this, the portfolio is essentially flat cash and scaling would
/// blow up toward infinity.
const MIN_ANNUALIZED_VOL_EPSILON: f64 = 1e-6;

/// Direction of a scheduled DCA cashflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CashFlowDirection {
    Contribute,
    Withdraw,
}

/// Cadence for scheduled DCA contributions or withdrawals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DcaFrequency {
    Weekly,
    Biweekly,
    Monthly,
    Quarterly,
}

/// Calendar cadence for [`RebalanceSchedule::Calendar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebalanceCadence {
    Daily,
    Monthly,
    Quarterly,
    Yearly,
}

/// Declarative schedule for [`Strategy::TimeBasedRebalance`].
///
/// Using a tagged enum instead of three sibling `Option` fields makes invalid combinations
/// (missing both or mixing calendar + interval) unrepresentable at compile time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Controls how cash dividends are deployed on ex-dividend dates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DividendPolicy {
    /// Pool cash dividends and water-fill the most underweight active slices (system default).
    #[default]
    WaterFill,
    /// Reinvest every dividend directly back into the paying equity (DRIP).
    Drip,
}

/// Controls how [`Strategy::VolatilityTargeting`] adjusts its volatility target when upstream
/// strategies (such as [`Strategy::TrendFollowing`]) move part of the portfolio into cash.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolTargetMode {
    /// Always target the full `target_vol_pct` across whichever holdings remain active.
    Fixed,
    /// Scale `target_vol_pct` proportionally by active trend breadth so idle risk budget sits in cash.
    #[default]
    BreadthScaled,
}

/// Annualized financing rate charged on negative (borrowed) cash balances.
///
/// Positive cash balances always earn the prevailing risk-free rate (`^IRX` or fixed RF);
/// `BorrowRate` governs only the cost of margin debt.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BorrowRate {
    /// Floating rate equal to the prevailing daily risk-free rate (`^IRX`) plus a fixed spread
    /// in percentage points (default `1.5%`, i.e. `^IRX + 1.5%`).
    RiskFreePlusSpread { spread_pct: f64 },
    /// Constant annualized borrowing rate in percentage points (e.g. `6.5%`).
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
    /// Converts this annualized margin borrow rate into a non-negative per-trading-day accrual rate.
    #[must_use]
    pub fn daily_rate(self, daily_rf_rate: f64) -> f64 {
        match self {
            Self::RiskFreePlusSpread { spread_pct } => {
                (daily_rf_rate + (spread_pct / 100.0) / TRADING_DAYS_PER_YEAR).max(0.0)
            }
            Self::Fixed { rate_pct } => ((rate_pct / 100.0) / TRADING_DAYS_PER_YEAR).max(0.0),
        }
    }

    fn validate(self, clean_name: &str) -> Result<Self, BacktestError> {
        match self {
            Self::RiskFreePlusSpread { spread_pct } => {
                if !spread_pct.is_finite()
                    || !(MIN_BORROW_SPREAD_PCT..=MAX_BORROW_SPREAD_PCT).contains(&spread_pct)
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': borrow spread must be between {MIN_BORROW_SPREAD_PCT}% and {MAX_BORROW_SPREAD_PCT}%."
                    )));
                }
                Ok(Self::RiskFreePlusSpread { spread_pct })
            }
            Self::Fixed { rate_pct } => {
                if !rate_pct.is_finite()
                    || !(MIN_FIXED_BORROW_RATE_PCT..=MAX_FIXED_BORROW_RATE_PCT).contains(&rate_pct)
                {
                    return Err(BacktestError::Validation(format!(
                        "Strategy '{clean_name}': fixed borrow rate must be between {MIN_FIXED_BORROW_RATE_PCT}% and {MAX_FIXED_BORROW_RATE_PCT}%."
                    )));
                }
                Ok(Self::Fixed { rate_pct })
            }
        }
    }
}

/// Check cadence for periodic leverage maintenance ([`LeverageMode::FixedRatio`] and
/// [`LeverageMode::FixedDebt`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeverageCheckFreq {
    Daily,
    Weekly,
    Monthly,
    Quarterly,
}

/// Declarative mode of a [`Strategy::Leverage`] rule.
///
/// Using a tagged enum makes invalid combinations (such as `FixedDebt` carrying a ratio or
/// `MaxLeverage` carrying a check frequency) unrepresentable at compile time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LeverageMode {
    /// Maintains a constant gross exposure multiplier (e.g. `1.5x` = 150% invested, -50% cash)
    /// re-maintained on `check_frequency`.
    FixedRatio {
        target_leverage: f64,
        check_frequency: LeverageCheckFreq,
    },
    /// Borrows a fixed dollar amount `debt_amount` at inception and keeps debt pinned at
    /// `-debt_amount` on each `check_frequency` by funding accrued interest from holdings/cash.
    FixedDebt {
        debt_amount: f64,
        check_frequency: LeverageCheckFreq,
    },
    /// Unlocks dynamic margin borrowing up to `max_leverage` for upstream dynamic scalers
    /// (such as [`Strategy::VolatilityTargeting`]) without forcing leverage on its own.
    MaxLeverage { max_leverage: f64 },
}

/// Read-only market data slice passed to stateless strategies for deterministic evaluation.
#[derive(Debug, Clone, Copy)]
pub struct MarketContext<'a> {
    pub day_index: usize,
    pub sim_start_index: usize,
    pub dates: &'a [String],
    /// Total-return (`adj_close`) price slices used for Trend, Risk Parity, and Vol Targeting signals.
    pub prices_by_ticker: &'a BTreeMap<String, &'a [f64]>,
    /// Split-adjusted ex-dividend valuation prices matching [`Account`] share units.
    pub valuation_prices_by_ticker: &'a BTreeMap<String, &'a [f64]>,
    pub risk_free_rate_pct: f64,
}

impl MarketContext<'_> {
    /// Returns the number of trading days elapsed since the start of the active simulation window.
    #[must_use]
    pub fn sim_day_offset(&self) -> usize {
        self.day_index.saturating_sub(self.sim_start_index)
    }

    /// Returns the total-return closing price of `ticker` on `day_index`, if available and positive.
    #[must_use]
    pub fn price_at(&self, ticker: &str, day_index: usize) -> Option<f64> {
        self.prices_by_ticker
            .get(ticker)
            .and_then(|series| series.get(day_index).copied())
            .filter(|p| p.is_finite() && *p > 0.0)
    }

    /// Returns the split-adjusted ex-dividend valuation price of `ticker` on `day_index`.
    #[must_use]
    pub fn valuation_price_at(&self, ticker: &str, day_index: usize) -> Option<f64> {
        self.valuation_prices_by_ticker
            .get(ticker)
            .and_then(|series| series.get(day_index).copied())
            .filter(|p| p.is_finite() && *p > 0.0)
    }

    /// Computes total market value of `portfolio` at the current `day_index`.
    #[must_use]
    pub fn portfolio_value(&self, portfolio: &Account) -> f64 {
        let mut total = portfolio.cash;
        for holding in &portfolio.holdings {
            match &holding.position {
                Position::Leaf { ticker, shares } => {
                    if let Some(price) = self.valuation_price_at(ticker, self.day_index) {
                        total += shares * price;
                    }
                }
                Position::SubAccount(sub) => {
                    total += self.portfolio_value(sub);
                }
            }
        }
        total
    }
}

/// Canonical execution phase for stateless strategies on a [`Account`] node.
///
/// Variant declaration order defines the derived `Ord` total order:
/// 1. `CashFlow` — external inflows/outflows (DCA)
/// 2. `BaseAllocation` — strategic base weights (Risk Parity)
/// 3. `SignalOverlay` — directional conviction multipliers (Trend Following)
/// 4. `RiskScaling` — portfolio-level volatility targeting / leverage scaling
/// 5. `RebalanceCheck` — drift-band or calendar rebalance triggers against final active targets
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StrategyPhase {
    CashFlow,
    BaseAllocation,
    SignalOverlay,
    RiskScaling,
    RebalanceCheck,
}

/// Serializable specification for a reusable, stateless strategy attached to a portfolio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Strategy {
    TrendFollowing {
        name: String,
        fast_lookback_days: usize,
        slow_lookback_days: usize,
        check_frequency: TrendRebalanceFreq,
        #[serde(default, skip_serializing_if = "Option::is_none")]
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
    /// Deducts prior calendar year realized capital gains and dividend taxes once per year
    /// (first trading day on or after April 15) directly from portfolio cash/holdings.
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

impl Strategy {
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
    ///
    /// Exhaustive matching guarantees every new [`Strategy`] variant must declare its phase.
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

    /// Applies this stateless strategy directly to `(account, plan)` for the current trading day.
    ///
    /// Dispatches statically on the enum without heap allocation or cloning strategy fields.
    pub fn apply(
        &self,
        account: Account,
        plan: DayTradePlan,
        ctx: &MarketContext<'_>,
    ) -> (Account, DayTradePlan) {
        self.apply_with_max_leverage(account, plan, ctx, None)
    }

    fn apply_with_max_leverage(
        &self,
        account: Account,
        plan: DayTradePlan,
        ctx: &MarketContext<'_>,
        explicit_max_leverage: Option<f64>,
    ) -> (Account, DayTradePlan) {
        match self {
            Self::TrendFollowing {
                name,
                fast_lookback_days,
                slow_lookback_days,
                check_frequency,
                cash_ticker,
            } => apply_trend_following(
                account,
                plan,
                ctx,
                name,
                *fast_lookback_days,
                *slow_lookback_days,
                *check_frequency,
                cash_ticker.as_deref(),
            ),
            Self::Dca {
                direction,
                amount,
                frequency,
                ..
            } => apply_dca(account, plan, ctx, *direction, *amount, *frequency),
            Self::DriftBandRebalance { threshold_pct, .. } => {
                apply_drift_band_rebalance(account, plan, ctx, *threshold_pct)
            }
            Self::TimeBasedRebalance { name, schedule } => {
                apply_time_based_rebalance(account, plan, ctx, name, schedule)
            }
            Self::RiskParity {
                name,
                vol_lookback_days,
                check_frequency,
            } => apply_risk_parity(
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
            } => apply_volatility_targeting(
                account,
                plan,
                ctx,
                name,
                *target_vol_pct,
                *vol_lookback_days,
                explicit_max_leverage.unwrap_or(1.0),
                *target_mode,
                *check_frequency,
            ),
            Self::Leverage { name, mode, .. } => apply_leverage(account, plan, ctx, name, mode),
            // Declarative account-level policies evaluated directly in `backtest.rs`
            // (`Account::apply_dividends_with_total` and `AnnualTaxTracker` / `Account::pay_tax`).
            Self::DividendReinvestment { .. } | Self::TaxDrag { .. } => (account, plan),
        }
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

/// Computes the dual-window binary trend multiplier for a single leaf ticker:
/// - Both positive → `1.0`
/// - One positive → `0.5`
/// - Neither positive → `0.0`
fn trend_signal_multiplier(
    ticker: &str,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    ctx: &MarketContext<'_>,
) -> f64 {
    let Some(cur) = ctx.price_at(ticker, ctx.day_index) else {
        return 1.0;
    };
    let fast_positive = if ctx.day_index >= fast_lookback_days {
        ctx.price_at(ticker, ctx.day_index - fast_lookback_days)
            .is_none_or(|prev| cur > prev)
    } else {
        true
    };
    let slow_positive = if ctx.day_index >= slow_lookback_days {
        ctx.price_at(ticker, ctx.day_index - slow_lookback_days)
            .is_none_or(|prev| cur > prev)
    } else {
        true
    };

    match (fast_positive, slow_positive) {
        (true, true) => 1.0,
        (true, false) | (false, true) => 0.5,
        (false, false) => 0.0,
    }
}

fn apply_trend_node(
    portfolio: &mut Account,
    ctx: &MarketContext<'_>,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    cash_ticker: Option<&str>,
) -> bool {
    let mut changed = false;
    let mut active_sum = 0.0;

    for holding in &mut portfolio.holdings {
        match &mut holding.position {
            Position::Leaf { ticker, .. } => {
                // Synthetic cash-parking slice has base_target_weight == 0.0 and is updated below.
                let is_synthetic_parking =
                    holding.base_target_weight == 0.0 && cash_ticker == Some(ticker.as_str());
                if is_synthetic_parking {
                    continue;
                }
                let mult =
                    trend_signal_multiplier(ticker, fast_lookback_days, slow_lookback_days, ctx);
                holding.exposure_scale = mult;
                let next_weight = holding.base_target_weight * mult;
                if (next_weight - holding.active_target_weight).abs() > WEIGHT_EPSILON {
                    holding.active_target_weight = next_weight;
                    changed = true;
                }
                active_sum += holding.active_target_weight;
            }
            Position::SubAccount(sub) => {
                // Respect a sub-portfolio's own TrendFollowing override rather than clobbering its leaves.
                let has_own_trend = sub
                    .strategies
                    .iter()
                    .any(|s| matches!(s, Strategy::TrendFollowing { .. }));
                if !has_own_trend
                    && apply_trend_node(
                        sub,
                        ctx,
                        fast_lookback_days,
                        slow_lookback_days,
                        cash_ticker,
                    )
                {
                    changed = true;
                }
                active_sum += holding.active_target_weight;
            }
        }
    }

    let unallocated = (1.0 - active_sum).clamp(0.0, 1.0);

    if let Some(cash_sym) = cash_ticker {
        if portfolio.cash_target_weight.abs() > WEIGHT_EPSILON {
            portfolio.cash_target_weight = 0.0;
            changed = true;
        }
        if let Some(existing) = portfolio
            .holdings
            .iter_mut()
            .find(|h| matches!(&h.position, Position::Leaf { ticker, .. } if ticker == cash_sym))
        {
            let target_for_cash = if existing.base_target_weight == 0.0 {
                unallocated
            } else {
                existing.active_target_weight + unallocated
            };
            if (target_for_cash - existing.active_target_weight).abs() > WEIGHT_EPSILON {
                existing.active_target_weight = target_for_cash;
                changed = true;
            }
        } else if unallocated > WEIGHT_EPSILON {
            portfolio.holdings.push(Holding {
                base_target_weight: 0.0,
                exposure_scale: 1.0,
                active_target_weight: unallocated,
                position: Position::Leaf {
                    ticker: cash_sym.to_string(),
                    shares: 0.0,
                },
            });
            changed = true;
        }
    } else if (unallocated - portfolio.cash_target_weight).abs() > WEIGHT_EPSILON {
        portfolio.cash_target_weight = unallocated;
        changed = true;
    }

    changed
}

#[allow(clippy::too_many_arguments)]
fn apply_trend_following(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    fast_lookback_days: usize,
    slow_lookback_days: usize,
    check_frequency: TrendRebalanceFreq,
    cash_ticker: Option<&str>,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }
    if apply_trend_node(
        &mut account,
        ctx,
        fast_lookback_days,
        slow_lookback_days,
        cash_ticker,
    ) {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}

/// Allocates a dollar cash flow across slices via exact closed-form water-filling:
/// - **Contributions (`deployable > 0`)**: raises the most underweight slice(s) first (lowest
///   `value_i / norm_weight_i`), equalizing them up to each subsequent slice until all active
///   slices reach target, then distributes any remaining cash across all active slices at target weights.
/// - **Withdrawals (`deployable < 0`)**: drains any zero-target holdings first, then sells from
///   the most overweight slice(s) first (highest `value_i / norm_weight_i`) until all active
///   slices reach target, then withdraws proportionally across all active slices.
pub(crate) fn water_fill_slice_deltas(
    slice_values: &[f64],
    active_weights: &[f64],
    deployable: f64,
) -> Vec<f64> {
    let n = slice_values.len();
    let mut deltas = vec![0.0; n];
    if n == 0 || !deployable.is_finite() || deployable.abs() <= DOLLAR_EPSILON {
        return deltas;
    }

    let active_sum: f64 = active_weights
        .iter()
        .copied()
        .filter(|w| *w > ZERO_DENOMINATOR_EPSILON)
        .sum();

    if deployable > 0.0 {
        if active_sum <= ZERO_DENOMINATOR_EPSILON {
            return deltas;
        }
        // `(idx, normalized_weight, current_value, fullness_ratio = value / norm_weight)`
        let mut items: Vec<(usize, f64, f64, f64)> = slice_values
            .iter()
            .zip(active_weights.iter())
            .enumerate()
            .filter_map(|(idx, (&val, &w))| {
                if w > ZERO_DENOMINATOR_EPSILON {
                    let p = w / active_sum;
                    let v = val.max(0.0);
                    Some((idx, p, v, v / p))
                } else {
                    None
                }
            })
            .collect();
        if items.is_empty() {
            return deltas;
        }
        items.sort_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)));

        let mut remaining = deployable;
        let mut cur_r = items[0].3;
        let mut cum_p = 0.0;
        let mut final_r = cur_r;

        for k in 0..items.len() {
            cum_p += items[k].1;
            if k + 1 < items.len() {
                let next_r = items[k + 1].3;
                let needed = (next_r - cur_r) * cum_p;
                if remaining >= needed {
                    remaining -= needed;
                    cur_r = next_r;
                    final_r = next_r;
                } else {
                    final_r = cur_r + remaining / cum_p;
                    break;
                }
            } else {
                final_r = cur_r + remaining / cum_p;
            }
        }

        for (idx, p, v, r) in items {
            if r < final_r {
                deltas[idx] = (final_r * p - v).max(0.0);
            }
        }
        return deltas;
    }

    // Withdrawal (`deployable < 0`): drain zero-target holdings first, then most overweight active slices.
    let mut remaining = -deployable;
    for (idx, (&val, &w)) in slice_values.iter().zip(active_weights.iter()).enumerate() {
        if w <= ZERO_DENOMINATOR_EPSILON && val > DOLLAR_EPSILON && remaining > DOLLAR_EPSILON {
            let take = val.min(remaining);
            deltas[idx] = -take;
            remaining -= take;
        }
    }
    if remaining <= DOLLAR_EPSILON || active_sum <= ZERO_DENOMINATOR_EPSILON {
        return deltas;
    }

    let mut items: Vec<(usize, f64, f64, f64)> = slice_values
        .iter()
        .zip(active_weights.iter())
        .enumerate()
        .filter_map(|(idx, (&val, &w))| {
            if w > ZERO_DENOMINATOR_EPSILON {
                let p = w / active_sum;
                let v = val.max(0.0);
                Some((idx, p, v, v / p))
            } else {
                None
            }
        })
        .collect();
    if items.is_empty() {
        return deltas;
    }
    // Descending by fullness ratio (most overweight first).
    items.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| a.0.cmp(&b.0)));

    let mut cur_r = items[0].3;
    let mut cum_p = 0.0;
    let mut final_r = cur_r;

    for k in 0..items.len() {
        cum_p += items[k].1;
        let next_r = if k + 1 < items.len() {
            items[k + 1].3
        } else {
            0.0
        };
        let available = (cur_r - next_r) * cum_p;
        if remaining >= available {
            remaining -= available;
            cur_r = next_r;
            final_r = next_r;
        } else {
            final_r = (cur_r - remaining / cum_p).max(0.0);
            break;
        }
    }

    for (idx, p, v, r) in items {
        if r > final_r {
            deltas[idx] = -(v - final_r * p).max(0.0);
        }
    }
    deltas
}

fn apply_dca(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    direction: CashFlowDirection,
    amount: f64,
    frequency: DcaFrequency,
) -> (Account, DayTradePlan) {
    let sim_offset = ctx.sim_day_offset();
    if sim_offset == 0 {
        return (account, plan);
    }
    let triggered = match frequency {
        DcaFrequency::Biweekly => sim_offset.is_multiple_of(10),
        _ => should_trigger_dca(frequency, ctx.day_index, ctx.dates),
    };
    if !triggered {
        return (account, plan);
    }

    let current_val = ctx.portfolio_value(&account).max(0.0);
    let signed_flow = match direction {
        CashFlowDirection::Contribute => amount,
        CashFlowDirection::Withdraw => -amount.min(current_val),
    };

    if signed_flow.abs() <= DOLLAR_EPSILON {
        return (account, plan);
    }

    account.cash += signed_flow;
    plan.cash_flow += signed_flow;

    let post_flow_total = (current_val + signed_flow).max(0.0);
    let target_cash = post_flow_total * account.cash_target_weight;
    let existing_deltas = plan.slice_adjustments();
    let queued_deployed: f64 = existing_deltas.iter().sum();
    let deployable = (account.cash - queued_deployed) - target_cash;

    if deployable.abs() > DOLLAR_EPSILON {
        let slice_values: Vec<f64> = account
            .holdings
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let base_val = match &h.position {
                    Position::Leaf { ticker, shares } => {
                        ctx.valuation_price_at(ticker, ctx.day_index).unwrap_or(0.0) * shares
                    }
                    Position::SubAccount(sub) => ctx.portfolio_value(sub),
                };
                (base_val + existing_deltas.get(i).copied().unwrap_or(0.0)).max(0.0)
            })
            .collect();
        let active_weights: Vec<f64> = account
            .holdings
            .iter()
            .map(|h| h.active_target_weight.max(0.0))
            .collect();
        let deltas = water_fill_slice_deltas(&slice_values, &active_weights, deployable);
        plan.request_slice_adjustments(account.holdings.len(), deltas);
    }

    (account, plan)
}

/// Computes the worst-drifted direct slice of `portfolio` at `ctx.day_index`, projecting any
/// queued per-slice adjustments (e.g. water-filled DCA contributions) so drift-healing cash flows
/// are reflected before drift-band rebalancing evaluates its band.
fn worst_slice_drift(
    portfolio: &Account,
    plan: &DayTradePlan,
    ctx: &MarketContext<'_>,
) -> Option<(String, f64)> {
    let total_value = ctx.portfolio_value(portfolio);
    if total_value <= DOLLAR_EPSILON {
        return None;
    }

    let pending_deltas = plan.slice_adjustments();
    let deployed_sum: f64 = pending_deltas.iter().sum();

    let mut max_abs_drift = -1.0;
    let mut worst_signed_drift = 0.0;
    let mut worst_label = portfolio.name.clone();

    for (i, holding) in portfolio.holdings.iter().enumerate() {
        let raw_val = match &holding.position {
            Position::Leaf { ticker, shares } => {
                ctx.valuation_price_at(ticker, ctx.day_index).unwrap_or(0.0) * shares
            }
            Position::SubAccount(sub) => ctx.portfolio_value(sub),
        };
        let child_val = (raw_val + pending_deltas.get(i).copied().unwrap_or(0.0)).max(0.0);
        let current_w = child_val / total_value;
        let drift = current_w - holding.active_target_weight;
        let abs_d = drift.abs();
        if abs_d > max_abs_drift + DRIFT_TIE_EPSILON
            || ((abs_d - max_abs_drift).abs() <= DRIFT_TIE_EPSILON && drift > 0.0)
        {
            max_abs_drift = abs_d;
            worst_signed_drift = drift;
            worst_label = holding.label().to_string();
        }
    }

    let effective_cash = portfolio.cash - deployed_sum;
    if portfolio.cash_target_weight.abs() > WEIGHT_EPSILON
        || effective_cash.abs() > REPORTABLE_DOLLAR_EPSILON
    {
        let cash_w = effective_cash / total_value;
        let drift = cash_w - portfolio.cash_target_weight;
        let abs_d = drift.abs();
        if abs_d > max_abs_drift + DRIFT_TIE_EPSILON {
            worst_signed_drift = drift;
            worst_label = "CASH".to_string();
        }
    }

    Some((worst_label, worst_signed_drift))
}

fn apply_drift_band_rebalance(
    account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    threshold_pct: f64,
) -> (Account, DayTradePlan) {
    if ctx.sim_day_offset() == 0 {
        return (account, plan);
    }
    let band = threshold_pct / 100.0;
    if let Some((worst_label, signed_drift)) = worst_slice_drift(&account, &plan, ctx)
        && signed_drift.abs() >= band - WEIGHT_EPSILON
    {
        plan.request_rebalance(RebalanceTrigger::DriftBand {
            ticker: worst_label,
            drift_pct: signed_drift * 100.0,
        });
    }
    (account, plan)
}

fn apply_time_based_rebalance(
    account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    schedule: &RebalanceSchedule,
) -> (Account, DayTradePlan) {
    if ctx.sim_day_offset() == 0 {
        return (account, plan);
    }
    let triggered = match schedule {
        RebalanceSchedule::Calendar { cadence } => {
            should_trigger_cadence_rebalance(*cadence, ctx.day_index, ctx.dates)
        }
        RebalanceSchedule::Interval {
            start_date,
            interval_days,
        } => should_trigger_time_rebalance(start_date, *interval_days, ctx.day_index, ctx.dates),
    };

    if !triggered {
        return (account, plan);
    }
    let drift_pct = worst_slice_drift(&account, &plan, ctx).map_or(0.0, |(_, d)| d * 100.0);
    plan.request_rebalance(RebalanceTrigger::Calendar {
        strategy: name.to_string(),
        drift_pct,
    });
    (account, plan)
}

/// Computes per-asset sample annualized volatilities in `O(N * W)` without allocating a covariance matrix.
fn compute_annualized_vols(window_returns: &[&[f64]]) -> Vec<f64> {
    let m = window_returns.first().map_or(0, |row| row.len());
    let denom = (m as f64 - 1.0).max(1.0);
    let sample_count = m.max(1) as f64;
    let ann_scale = TRADING_DAYS_PER_YEAR.sqrt();

    window_returns
        .iter()
        .map(|row| {
            let mean = row.iter().sum::<f64>() / sample_count;
            let var = row
                .iter()
                .map(|&r| {
                    let diff = r - mean;
                    diff * diff
                })
                .sum::<f64>()
                / denom;
            var.max(0.0).sqrt() * ann_scale
        })
        .collect()
}

/// Computes annualized portfolio volatility $\sqrt{w^T \Sigma w \cdot 252}$ in `O(N * W)` by
/// evaluating the sample standard deviation of the weighted daily return stream $r_p(t) = \sum_i w_i r_i(t)$.
fn portfolio_ann_vol_from_returns(weights: &[f64], window_returns: &[&[f64]]) -> f64 {
    let m = window_returns.first().map_or(0, |row| row.len());
    if m < 2 {
        return 0.0;
    }

    let mut weighted_series = vec![0.0; m];
    for (&wi, row) in weights.iter().zip(window_returns.iter()) {
        if wi == 0.0 {
            continue;
        }
        for (acc, &r) in weighted_series.iter_mut().zip(row.iter()) {
            *acc += wi * r;
        }
    }

    let mean = weighted_series.iter().sum::<f64>() / (m as f64);
    let denom = (m as f64 - 1.0).max(1.0);
    let daily_var = weighted_series
        .iter()
        .map(|&rp| {
            let diff = rp - mean;
            diff * diff
        })
        .sum::<f64>()
        / denom;
    daily_var.max(0.0).sqrt() * TRADING_DAYS_PER_YEAR.sqrt()
}

/// Computes trailing daily returns of length `win` ending at `ctx.day_index` for one [`Holding`].
///
/// Works for both leaf tickers and nested sub-portfolios (via normalized look-through base weights).
fn holding_daily_returns(
    holding: &Holding,
    ctx: &MarketContext<'_>,
    win: usize,
) -> Option<Vec<f64>> {
    if win < 2 || ctx.day_index < win {
        return None;
    }
    let start = ctx.day_index + 1 - win;
    let mut out = Vec::with_capacity(win);

    match &holding.position {
        Position::Leaf { ticker, .. } => {
            let series = ctx.prices_by_ticker.get(ticker)?;
            for t in start..=ctx.day_index {
                let prev = *series.get(t - 1)?;
                let cur = *series.get(t)?;
                if !prev.is_finite() || prev <= 0.0 || !cur.is_finite() || cur <= 0.0 {
                    return None;
                }
                out.push((cur / prev) - 1.0);
            }
        }
        Position::SubAccount(sub) => {
            let leaf_weights = sub.lookthrough_base_leaf_weights();
            if leaf_weights.is_empty() {
                return None;
            }
            // Hoist BTreeMap price-series lookups outside the rolling window loop.
            let mut resolved_series: Vec<(&[f64], f64)> = Vec::with_capacity(leaf_weights.len());
            for (ticker, &w) in &leaf_weights {
                let series = *ctx.prices_by_ticker.get(ticker)?;
                if ctx.day_index >= series.len() {
                    return None;
                }
                resolved_series.push((series, w));
            }
            for t in start..=ctx.day_index {
                let mut weighted_ret = 0.0;
                for &(series, w) in &resolved_series {
                    let prev = series[t - 1];
                    let cur = series[t];
                    if !prev.is_finite() || prev <= 0.0 || !cur.is_finite() || cur <= 0.0 {
                        return None;
                    }
                    weighted_ret += w * ((cur / prev) - 1.0);
                }
                out.push(weighted_ret);
            }
        }
    }

    Some(out)
}

/// Assigns residual `1.0 - gross_active` either to a synthetic cash-parking holding (when unlevered)
/// or to `portfolio.cash_target_weight` (including negative margin borrowing when levered).
fn assign_residual_cash(portfolio: &mut Account, gross_active: f64) -> bool {
    let residual = 1.0 - gross_active;
    let mut changed = false;

    if let Some(parking) = portfolio
        .holdings
        .iter_mut()
        .find(|h| h.base_target_weight == 0.0 && matches!(h.position, Position::Leaf { .. }))
    {
        if residual > 0.0 {
            if (parking.active_target_weight - residual).abs() > WEIGHT_EPSILON {
                parking.active_target_weight = residual;
                changed = true;
            }
            if portfolio.cash_target_weight.abs() > WEIGHT_EPSILON {
                portfolio.cash_target_weight = 0.0;
                changed = true;
            }
            return changed;
        }
        if parking.active_target_weight.abs() > WEIGHT_EPSILON {
            parking.active_target_weight = 0.0;
            changed = true;
        }
    }

    if (portfolio.cash_target_weight - residual).abs() > WEIGHT_EPSILON {
        portfolio.cash_target_weight = residual;
        changed = true;
    }
    changed
}

/// Inverse-volatility risk parity: reweights direct holdings inversely to trailing realized
/// volatility (`1 / σ_i`) while preserving any active `exposure_scale` multiplier.
fn apply_risk_parity(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    vol_lookback_days: usize,
    check_frequency: TrendRebalanceFreq,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }

    let eligible_indices: Vec<usize> = account
        .holdings
        .iter()
        .enumerate()
        .filter(|(_, h)| h.base_target_weight > 0.0)
        .map(|(i, _)| i)
        .collect();
    if eligible_indices.len() < 2 {
        return (account, plan);
    }

    let win = eligible_indices
        .iter()
        .map(|&idx| holding_available_returns(&account.holdings[idx], ctx, vol_lookback_days))
        .min()
        .unwrap_or(0);
    if win < MIN_VOL_LOOKBACK_DAYS {
        return (account, plan);
    }

    let mut return_rows = Vec::with_capacity(eligible_indices.len());
    for &idx in &eligible_indices {
        let Some(row) = holding_daily_returns(&account.holdings[idx], ctx, win) else {
            return (account, plan);
        };
        return_rows.push(row);
    }
    let slices: Vec<&[f64]> = return_rows.iter().map(Vec::as_slice).collect();
    let vols = compute_annualized_vols(&slices);

    let inv_vols: Vec<f64> = vols.iter().map(|&v| 1.0 / v.max(0.01)).collect();
    let inv_sum: f64 = inv_vols.iter().sum();
    if !inv_sum.is_finite() || inv_sum <= ZERO_DENOMINATOR_EPSILON {
        return (account, plan);
    }

    let mut changed = false;
    let mut gross_active = 0.0;
    for (&idx, &inv_v) in eligible_indices.iter().zip(inv_vols.iter()) {
        let rp_weight = inv_v / inv_sum;
        let holding = &mut account.holdings[idx];
        if (holding.base_target_weight - rp_weight).abs() > WEIGHT_EPSILON {
            holding.base_target_weight = rp_weight;
            changed = true;
        }
        let next_active = rp_weight * holding.exposure_scale;
        if (holding.active_target_weight - next_active).abs() > WEIGHT_EPSILON {
            holding.active_target_weight = next_active;
            changed = true;
        }
        gross_active += holding.active_target_weight;
    }

    if assign_residual_cash(&mut account, gross_active) {
        changed = true;
    }

    if changed {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}

/// Covariance-aware volatility targeting with optional breadth scaling and dynamic leverage
/// (unlevered `<= 1.0x` by default unless paired with [`Strategy::Leverage`] `MaxLeverage`).
#[allow(clippy::too_many_arguments)]
fn apply_volatility_targeting(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    target_vol_pct: f64,
    vol_lookback_days: usize,
    max_leverage: f64,
    target_mode: VolTargetMode,
    check_frequency: TrendRebalanceFreq,
) -> (Account, DayTradePlan) {
    if !should_check_trend(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) {
        return (account, plan);
    }

    let eligible_indices: Vec<usize> = account
        .holdings
        .iter()
        .enumerate()
        .filter(|(_, h)| h.base_target_weight > 0.0)
        .map(|(i, _)| i)
        .collect();
    if eligible_indices.is_empty() {
        return (account, plan);
    }

    let win = eligible_indices
        .iter()
        .map(|&idx| holding_available_returns(&account.holdings[idx], ctx, vol_lookback_days))
        .min()
        .unwrap_or(0);
    if win < MIN_VOL_LOOKBACK_DAYS {
        return (account, plan);
    }

    let mut return_rows = Vec::with_capacity(eligible_indices.len());
    let mut unscaled = Vec::with_capacity(eligible_indices.len());
    let mut breadth_sum = 0.0;

    for &idx in &eligible_indices {
        let holding = &account.holdings[idx];
        let Some(row) = holding_daily_returns(holding, ctx, win) else {
            return (account, plan);
        };
        return_rows.push(row);
        let sig = match &holding.position {
            Position::Leaf { .. } => holding.exposure_scale.clamp(0.0, 1.0),
            Position::SubAccount(sub) => {
                (holding.exposure_scale * sub.effective_exposure()).clamp(0.0, 1.0)
            }
        };
        unscaled.push(holding.base_target_weight * sig);
        breadth_sum += sig;
    }

    let slices: Vec<&[f64]> = return_rows.iter().map(Vec::as_slice).collect();

    let breadth = breadth_sum / (eligible_indices.len() as f64);
    let max_vol = target_vol_pct / 100.0;
    let effective_target_vol = match target_mode {
        VolTargetMode::BreadthScaled => max_vol * breadth,
        VolTargetMode::Fixed => max_vol,
    };

    let mut final_weights = if effective_target_vol <= WEIGHT_EPSILON {
        vec![0.0; eligible_indices.len()]
    } else {
        let unscaled_vol = portfolio_ann_vol_from_returns(&unscaled, &slices);
        if unscaled_vol > MIN_ANNUALIZED_VOL_EPSILON {
            let scale = effective_target_vol / unscaled_vol;
            unscaled.iter().map(|&w| w * scale).collect()
        } else {
            vec![0.0; eligible_indices.len()]
        }
    };

    let gross: f64 = final_weights.iter().map(|w| w.abs()).sum();
    if gross > max_leverage && gross > WEIGHT_EPSILON {
        let cap_scale = max_leverage / gross;
        for w in &mut final_weights {
            *w *= cap_scale;
        }
    }

    let mut changed = false;
    let mut gross_active = 0.0;
    for (&idx, &w) in eligible_indices.iter().zip(final_weights.iter()) {
        let holding = &mut account.holdings[idx];
        if (holding.active_target_weight - w).abs() > WEIGHT_EPSILON {
            holding.active_target_weight = w;
            changed = true;
        }
        gross_active += w;
    }

    if assign_residual_cash(&mut account, gross_active) {
        changed = true;
    }

    if changed {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }
    (account, plan)
}

fn should_check_leverage(
    freq: LeverageCheckFreq,
    day_index: usize,
    sim_offset: usize,
    dates: &[String],
) -> bool {
    if sim_offset == 0 {
        return true;
    }
    match freq {
        LeverageCheckFreq::Daily => true,
        LeverageCheckFreq::Weekly => date_changed_week(dates, day_index),
        LeverageCheckFreq::Monthly => date_changed_month(dates, day_index),
        LeverageCheckFreq::Quarterly => date_changed_quarter(dates, day_index),
    }
}

/// Returns true when any holding or cash balance differs from its current target dollar allocation
/// by more than [`REPORTABLE_DOLLAR_EPSILON`].
fn account_deviates_from_targets(
    account: &Account,
    plan: &DayTradePlan,
    ctx: &MarketContext<'_>,
) -> bool {
    let total_value = ctx.portfolio_value(account);
    if total_value <= DOLLAR_EPSILON {
        return false;
    }
    let pending_deltas = plan.slice_adjustments();
    let deployed_sum: f64 = pending_deltas.iter().sum();

    for (i, holding) in account.holdings.iter().enumerate() {
        let raw_val = match &holding.position {
            Position::Leaf { ticker, shares } => {
                ctx.valuation_price_at(ticker, ctx.day_index).unwrap_or(0.0) * shares
            }
            Position::SubAccount(sub) => ctx.portfolio_value(sub),
        };
        let current_val = (raw_val + pending_deltas.get(i).copied().unwrap_or(0.0)).max(0.0);
        let target_val = total_value * holding.active_target_weight;
        if (current_val - target_val).abs() > REPORTABLE_DOLLAR_EPSILON {
            return true;
        }
    }

    let effective_cash = account.cash - deployed_sum;
    let target_cash = total_value * account.cash_target_weight;
    (effective_cash - target_cash).abs() > REPORTABLE_DOLLAR_EPSILON
}

/// Applies a [`Strategy::Leverage`] rule (`FixedRatio`, `FixedDebt`, or `MaxLeverage`).
///
/// Always keeps `active_target_weight` and `cash_target_weight` synchronized with the desired
/// leverage profile so upstream signal changes (Risk Parity, Trend) and downstream drift checks
/// (`DriftBandRebalance`) evaluate against truthful levered targets, while only triggering a
/// scheduled leverage maintenance rebalance on `check_frequency` dates.
fn apply_leverage(
    mut account: Account,
    mut plan: DayTradePlan,
    ctx: &MarketContext<'_>,
    name: &str,
    mode: &LeverageMode,
) -> (Account, DayTradePlan) {
    let (multiplier, check_frequency) = match mode {
        LeverageMode::MaxLeverage { .. } => return (account, plan),
        LeverageMode::FixedRatio {
            target_leverage,
            check_frequency,
        } => (*target_leverage, *check_frequency),
        LeverageMode::FixedDebt {
            debt_amount,
            check_frequency,
        } => {
            let equity = ctx.portfolio_value(&account);
            if equity <= DOLLAR_EPSILON {
                return (account, plan);
            }
            (1.0 + debt_amount / equity, *check_frequency)
        }
    };

    let mut gross_active = 0.0;
    for holding in &mut account.holdings {
        if holding.base_target_weight <= 0.0 {
            continue;
        }
        let target = holding.base_target_weight * holding.exposure_scale * multiplier;
        holding.active_target_weight = target;
        gross_active += target;
    }
    assign_residual_cash(&mut account, gross_active);

    if should_check_leverage(
        check_frequency,
        ctx.day_index,
        ctx.sim_day_offset(),
        ctx.dates,
    ) && account_deviates_from_targets(&account, &plan, ctx)
    {
        plan.request_rebalance(RebalanceTrigger::Signal {
            strategy: name.to_string(),
        });
    }

    (account, plan)
}

/// Returns true when a calendar-cadence rebalance should execute on `day_index`.
#[must_use]
pub fn should_trigger_cadence_rebalance(
    cadence: RebalanceCadence,
    day_index: usize,
    dates: &[String],
) -> bool {
    if day_index == 0 {
        return false;
    }
    match cadence {
        RebalanceCadence::Daily => true,
        RebalanceCadence::Monthly => date_changed_month(dates, day_index),
        RebalanceCadence::Quarterly => date_changed_quarter(dates, day_index),
        RebalanceCadence::Yearly => date_changed_year(dates, day_index),
    }
}

fn date_changed_year(dates: &[String], day_index: usize) -> bool {
    let Some((prev, cur)) = parse_pair(dates, day_index) else {
        return false;
    };
    prev.year() != cur.year()
}

/// Returns true when `dates[day_index]` reaches or crosses an `anchor + k * interval_days` boundary.
#[must_use]
pub fn should_trigger_time_rebalance(
    start_date: &str,
    interval_days: u32,
    day_index: usize,
    dates: &[String],
) -> bool {
    if day_index == 0 || interval_days == 0 {
        return false;
    }
    let Some(anchor) = NaiveDate::parse_from_str(start_date.trim(), "%Y-%m-%d").ok() else {
        return false;
    };
    let Some((prev, cur)) = parse_pair(dates, day_index) else {
        return false;
    };
    if cur < anchor {
        return false;
    }
    if prev < anchor {
        return true;
    }
    let step = i64::from(interval_days);
    let prev_bucket = (prev - anchor).num_days() / step;
    let cur_bucket = (cur - anchor).num_days() / step;
    cur_bucket > prev_bucket
}

fn holding_available_returns(holding: &Holding, ctx: &MarketContext<'_>, max_win: usize) -> usize {
    let cap = ctx.day_index.min(max_win);
    match &holding.position {
        Position::Leaf { ticker, .. } => {
            let Some(&series) = ctx.prices_by_ticker.get(ticker) else {
                return 0;
            };
            if ctx.day_index >= series.len() {
                return 0;
            }
            let mut count = 0usize;
            while count < cap {
                let t = ctx.day_index - count;
                let cur = series[t];
                let prev = series[t - 1];
                if !cur.is_finite() || cur <= 0.0 || !prev.is_finite() || prev <= 0.0 {
                    break;
                }
                count += 1;
            }
            count
        }
        Position::SubAccount(sub) => {
            // Hoist look-through leaf resolution and price-series lookups outside the lookback loop.
            let leaves = sub.lookthrough_base_leaf_weights();
            if leaves.is_empty() {
                return 0;
            }
            let mut resolved_series: Vec<&[f64]> = Vec::with_capacity(leaves.len());
            for sym in leaves.keys() {
                let Some(&series) = ctx.prices_by_ticker.get(sym) else {
                    return 0;
                };
                if ctx.day_index >= series.len() {
                    return 0;
                }
                resolved_series.push(series);
            }
            let mut count = 0usize;
            while count < cap {
                let t = ctx.day_index - count;
                if !resolved_series.iter().all(|series| {
                    let cur = series[t];
                    let prev = series[t - 1];
                    cur.is_finite() && cur > 0.0 && prev.is_finite() && prev > 0.0
                }) {
                    break;
                }
                count += 1;
            }
            count
        }
    }
}

fn should_check_trend(
    freq: TrendRebalanceFreq,
    day_index: usize,
    sim_offset: usize,
    dates: &[String],
) -> bool {
    if sim_offset == 0 {
        return true;
    }
    match freq {
        TrendRebalanceFreq::Daily => true,
        TrendRebalanceFreq::Weekly => date_changed_week(dates, day_index),
        TrendRebalanceFreq::Monthly => date_changed_month(dates, day_index),
    }
}

/// Returns true when a scheduled DCA cashflow should execute on `day_index`.
#[must_use]
pub fn should_trigger_dca(freq: DcaFrequency, day_index: usize, dates: &[String]) -> bool {
    if day_index == 0 {
        return false;
    }
    match freq {
        DcaFrequency::Weekly => date_changed_week(dates, day_index),
        DcaFrequency::Biweekly => day_index.is_multiple_of(10),
        DcaFrequency::Monthly => date_changed_month(dates, day_index),
        DcaFrequency::Quarterly => date_changed_quarter(dates, day_index),
    }
}

fn parse_pair(dates: &[String], day_index: usize) -> Option<(NaiveDate, NaiveDate)> {
    let prev = dates.get(day_index.checked_sub(1)?)?;
    let cur = dates.get(day_index)?;
    Some((
        NaiveDate::parse_from_str(prev, "%Y-%m-%d").ok()?,
        NaiveDate::parse_from_str(cur, "%Y-%m-%d").ok()?,
    ))
}

fn date_changed_week(dates: &[String], day_index: usize) -> bool {
    let Some((prev, cur)) = parse_pair(dates, day_index) else {
        return false;
    };
    let p = prev.iso_week();
    let c = cur.iso_week();
    (p.year(), p.week()) != (c.year(), c.week())
}

fn date_changed_month(dates: &[String], day_index: usize) -> bool {
    let Some((prev, cur)) = parse_pair(dates, day_index) else {
        return false;
    };
    (prev.year(), prev.month()) != (cur.year(), cur.month())
}

fn date_changed_quarter(dates: &[String], day_index: usize) -> bool {
    let Some((prev, cur)) = parse_pair(dates, day_index) else {
        return false;
    };
    let pq = (prev.year(), (prev.month() - 1) / 3);
    let cq = (cur.year(), (cur.month() - 1) / 3);
    pq != cq
}

/// Applies attached strategies recursively across an [`Account`] tree (children first, then
/// parent), returning the updated [`Account`] paired with its ephemeral daily [`DayTradePlan`].
///
/// Uses `std::mem::take` to move the strategy list out temporarily while threading owned
/// `(Account, DayTradePlan)` values through each stateless strategy without cloning the strategy
/// definitions.
pub fn apply_strategies_recursive(
    mut account: Account,
    ctx: &MarketContext<'_>,
) -> (Account, DayTradePlan) {
    let mut child_plans = Vec::with_capacity(account.holdings.len());
    let mut revived_triggers: Vec<RebalanceTrigger> = Vec::new();
    for holding in &mut account.holdings {
        if let Position::SubAccount(sub) = &mut holding.position {
            let owned_sub = mem::replace(
                sub.as_mut(),
                Account {
                    name: String::new(),
                    cash: 0.0,
                    cash_target_weight: 0.0,
                    strategies: Vec::new(),
                    holdings: Vec::new(),
                },
            );
            let (child_account, child_plan) = apply_strategies_recursive(owned_sub, ctx);
            **sub = child_account;

            // If a parent risk-scaling strategy previously zeroed this sleeve while it was in cash,
            // restore its base allocation when the sleeve's own strategy turns exposure back on
            // between parent VolTarget checks.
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
        assign_residual_cash(&mut account, gross_active);
    }

    let strategies = mem::take(&mut account.strategies);
    let explicit_max_leverage = strategies.iter().find_map(|s| match s {
        Strategy::Leverage {
            mode: LeverageMode::MaxLeverage { max_leverage },
            ..
        } => Some(*max_leverage),
        _ => None,
    });
    let mut plan = DayTradePlan {
        action: None,
        cash_flow: 0.0,
        child_plans,
    };
    for trigger in revived_triggers {
        plan.request_rebalance(trigger);
    }
    for strategy in &strategies {
        (account, plan) =
            strategy.apply_with_max_leverage(account, plan, ctx, explicit_max_leverage);
    }
    account.strategies = strategies;
    (account, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice, TradeSide};

    fn ticker_slice(symbol: &str, weight: f64) -> PortfolioSlice {
        PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: symbol.to_string(),
            },
            weight,
        }
    }

    fn sub_slice(portfolio: Portfolio, weight: f64) -> PortfolioSlice {
        PortfolioSlice {
            target: AllocationTarget::Portfolio {
                portfolio: Box::new(portfolio),
            },
            weight,
        }
    }

    fn day_prices(
        prices_by_ticker: &BTreeMap<String, &[f64]>,
        idx: usize,
    ) -> BTreeMap<String, f64> {
        prices_by_ticker
            .iter()
            .map(|(k, v)| (k.clone(), v[idx]))
            .collect()
    }

    #[test]
    fn validate_rejects_invalid_trend_and_dca_configs() {
        let bad_trend = Strategy::TrendFollowing {
            name: "Bad".to_string(),
            fast_lookback_days: 50,
            slow_lookback_days: 20,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        };
        assert!(bad_trend.validate().is_err());

        let bad_dca = Strategy::Dca {
            name: "Zero".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 0.0,
            frequency: DcaFrequency::Monthly,
        };
        assert!(bad_dca.validate().is_err());

        let bad_ratio = Strategy::Leverage {
            name: "Too High".to_string(),
            mode: LeverageMode::FixedRatio {
                target_leverage: 6.0,
                check_frequency: LeverageCheckFreq::Monthly,
            },
            borrow_rate: BorrowRate::default(),
        };
        assert!(bad_ratio.validate().is_err());

        let bad_debt = Strategy::Leverage {
            name: "Zero Debt".to_string(),
            mode: LeverageMode::FixedDebt {
                debt_amount: 0.0,
                check_frequency: LeverageCheckFreq::Monthly,
            },
            borrow_rate: BorrowRate::default(),
        };
        assert!(bad_debt.validate().is_err());

        let bad_spread = Strategy::Leverage {
            name: "Neg Spread".to_string(),
            mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
            borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: -0.5 },
        };
        assert!(bad_spread.validate().is_err());

        let default_borrow = BorrowRate::default();
        assert_eq!(
            default_borrow,
            BorrowRate::RiskFreePlusSpread {
                spread_pct: DEFAULT_BORROW_SPREAD_PCT
            }
        );
    }

    #[test]
    fn trend_following_is_stateless_and_moves_downtrend_to_cash() {
        let trend = Strategy::TrendFollowing {
            name: "Trend 2/4".to_string(),
            fast_lookback_days: 2,
            slow_lookback_days: 4,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }
        .validate()
        .expect("valid trend");

        let spec = Portfolio {
            name: "SPY Only".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![trend.clone()],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec![
            "2024-01-02",
            "2024-01-03",
            "2024-01-04",
            "2024-01-05",
            "2024-01-08",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let spy_prices = [100.0, 98.0, 95.0, 92.0, 90.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        let ctx = MarketContext {
            day_index: 4,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };
        let (out_a, plan_a) = trend.apply(live.clone(), DayTradePlan::default(), &ctx);
        let (out_b, plan_b) = trend.apply(live.clone(), DayTradePlan::default(), &ctx);
        assert_eq!((&out_a, &plan_a), (&out_b, &plan_b));
        assert!((out_a.cash_target_weight - 1.0).abs() < 1e-9);

        let p4 = day_prices(&map, 4);
        let after = plan_a.execute(&out_a, &p4, &dates[4]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p4, &dates[4]).expect("diff");
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].ticker, "SPY");
        assert_eq!(trades[0].side, TradeSide::Sell);
        assert!((after.cash - 9_000.0).abs() < 1e-6);
    }

    #[test]
    fn trend_following_with_cash_ticker_routes_to_defensive_etf() {
        let trend = Strategy::TrendFollowing {
            name: "Trend to USFR".to_string(),
            fast_lookback_days: 1,
            slow_lookback_days: 2,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: Some("USFR".to_string()),
        }
        .validate()
        .expect("valid trend");

        let spec = Portfolio {
            name: "SPY Trend".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![trend],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-02", "2024-01-03", "2024-01-04"]
            .into_iter()
            .map(String::from)
            .collect();
        let spy_prices = [100.0, 95.0, 90.0];
        let usfr_prices = [50.0, 50.0, 50.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("USFR".to_string(), &usfr_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 2,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
        let p2 = day_prices(&map, 2);
        let after = plan.execute(&planned, &p2, &dates[2]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p2, &dates[2]).expect("diff");

        assert!(after.cash.abs() < 1e-6);
        let buy_usfr = trades
            .iter()
            .find(|t| t.ticker == "USFR")
            .expect("USFR trade");
        assert_eq!(buy_usfr.side, TradeSide::Buy);
        assert!((buy_usfr.dollar_amount - 9_000.0).abs() < 1e-6);
    }

    #[test]
    fn dca_contribute_and_withdraw_inject_cash_on_monthly_boundary() {
        let dca_in = Strategy::Dca {
            name: "Monthly +$1k".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 1_000.0,
            frequency: DcaFrequency::Monthly,
        }
        .validate()
        .expect("valid dca");

        let spec = Portfolio {
            name: "DCA BuyHold".to_string(),
            slices: vec![ticker_slice("SPY", 60.0), ticker_slice("GLDM", 40.0)],
            strategies: vec![dca_in],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-30", "2024-01-31", "2024-02-01"]
            .into_iter()
            .map(String::from)
            .collect();
        let spy_prices = [100.0, 110.0, 110.0];
        let gldm_prices = [100.0, 100.0, 100.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        let ctx_same = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };
        let (_acct_same, plan_same) = apply_strategies_recursive(live.clone(), &ctx_same);
        assert_eq!(plan_same.cash_flow(), 0.0);

        let ctx_new = MarketContext {
            day_index: 2,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };
        let (acct_new, plan_new) = apply_strategies_recursive(live.clone(), &ctx_new);
        assert!((plan_new.cash_flow() - 1_000.0).abs() < 1e-9);
        let p2 = day_prices(&map, 2);
        let after = plan_new
            .execute(&acct_new, &p2, &dates[2])
            .expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p2, &dates[2]).expect("diff");
        assert!(trades.iter().all(|t| t.side == TradeSide::Buy));
        let total_bought: f64 = trades.iter().map(|t| t.dollar_amount).sum();
        assert!((total_bought - 1_000.0).abs() < 1e-6);
    }

    #[test]
    fn dca_withdrawal_raises_cash_via_sells_and_clamps_at_zero() {
        let dca_out = Strategy::Dca {
            name: "Monthly -$2k".to_string(),
            direction: CashFlowDirection::Withdraw,
            amount: 2_000.0,
            frequency: DcaFrequency::Monthly,
        }
        .validate()
        .expect("valid dca");

        let spec = Portfolio {
            name: "Withdraw".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
            strategies: vec![dca_out],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-31", "2024-02-01"]
            .into_iter()
            .map(String::from)
            .collect();
        let spy_prices = [100.0, 100.0];
        let gldm_prices = [100.0, 100.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
        assert!((plan.cash_flow() + 2_000.0).abs() < 1e-9);
        let p1 = day_prices(&map, 1);
        let after = plan.execute(&planned, &p1, &dates[1]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, &dates[1]).expect("diff");
        assert!(trades.iter().all(|t| t.side == TradeSide::Sell));
        let total_sold: f64 = trades.iter().map(|t| t.dollar_amount).sum();
        assert!((total_sold - 2_000.0).abs() < 1e-6);
        assert!((after.total_value(&p1, &dates[1]).expect("val") - 8_000.0).abs() < 1e-6);
    }

    #[test]
    fn nested_subportfolio_strategy_only_affects_its_own_sleeve() {
        let trend = Strategy::TrendFollowing {
            name: "Sub Trend".to_string(),
            fast_lookback_days: 1,
            slow_lookback_days: 2,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        };
        let port_b = Portfolio {
            name: "Static B".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![],
        };
        let port_c = Portfolio {
            name: "Trend C".to_string(),
            slices: vec![ticker_slice("QQQ", 100.0)],
            strategies: vec![trend],
        };
        let root = Portfolio {
            name: "Blend A".to_string(),
            slices: vec![sub_slice(port_b, 50.0), sub_slice(port_c, 50.0)],
            strategies: vec![],
        }
        .validate()
        .expect("valid");

        let dates: Vec<String> = vec!["2024-01-02", "2024-01-03", "2024-01-04"]
            .into_iter()
            .map(String::from)
            .collect();
        let spy_prices = [100.0, 95.0, 90.0];
        let qqq_prices = [100.0, 95.0, 90.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("QQQ".to_string(), &qqq_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&root, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 2,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
        let p2 = day_prices(&map, 2);
        let after = plan.execute(&planned, &p2, &dates[2]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p2, &dates[2]).expect("diff");

        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].ticker, "QQQ");
        assert_eq!(trades[0].side, TradeSide::Sell);
    }

    #[test]
    fn validate_rejects_invalid_drift_and_time_rebalance_configs() {
        let bad_drift = Strategy::DriftBandRebalance {
            name: "Too small".to_string(),
            threshold_pct: 0.0,
        };
        assert!(bad_drift.validate().is_err());

        let bad_time_date = Strategy::TimeBasedRebalance {
            name: "Bad date".to_string(),
            schedule: RebalanceSchedule::Interval {
                start_date: "not-a-date".to_string(),
                interval_days: 30,
            },
        };
        assert!(bad_time_date.validate().is_err());

        let bad_time_interval = Strategy::TimeBasedRebalance {
            name: "Zero interval".to_string(),
            schedule: RebalanceSchedule::Interval {
                start_date: "2024-01-01".to_string(),
                interval_days: 0,
            },
        };
        assert!(bad_time_interval.validate().is_err());
    }

    #[test]
    fn drift_band_rebalance_strategy_triggers_only_when_band_breached() {
        let drift_strat = Strategy::DriftBandRebalance {
            name: "Drift ±3%".to_string(),
            threshold_pct: 3.0,
        }
        .validate()
        .expect("valid drift strategy");

        let spec = Portfolio {
            name: "50/50".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
            strategies: vec![drift_strat],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-02", "2024-01-03", "2024-01-04"]
            .into_iter()
            .map(String::from)
            .collect();
        let spy_prices = [100.0, 108.0, 115.0];
        let gldm_prices = [100.0, 100.0, 100.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        // Day 1: SPY=108 -> +1.92% drift (< 3%) -> no trades
        let ctx1 = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };
        let p1 = day_prices(&map, 1);
        let (planned1, plan1) = apply_strategies_recursive(live.clone(), &ctx1);
        let after1 = plan1.execute(&planned1, &p1, &dates[1]).expect("rebal1");
        let trades1 = Account::diff_trades(&live, &after1, &p1, &dates[1]).expect("diff1");
        assert!(trades1.is_empty());

        // Day 2: SPY=115 -> +3.49% drift (>= 3%) -> triggers netted Sell SPY / Buy GLDM
        let ctx2 = MarketContext {
            day_index: 2,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };
        let p2 = day_prices(&map, 2);
        let (planned2, plan2) = apply_strategies_recursive(after1.clone(), &ctx2);
        let triggers2 = plan2.rebalance_triggers();
        let after2 = plan2.execute(&planned2, &p2, &dates[2]).expect("rebal2");
        let trades2 = Account::diff_trades(&after1, &after2, &p2, &dates[2]).expect("diff2");
        assert_eq!(trades2.len(), 2);
        let trigger = triggers2.first().expect("trigger metadata");
        assert_eq!(trigger.label(), "SPY");
        assert!(trigger.drift_pct().expect("drift pct") > 3.0);
    }

    #[test]
    fn time_based_rebalance_strategy_triggers_on_interval_from_start_date() {
        let time_strat = Strategy::TimeBasedRebalance {
            name: "Every 30d".to_string(),
            schedule: RebalanceSchedule::Interval {
                start_date: "2024-01-10".to_string(),
                interval_days: 30,
            },
        }
        .validate()
        .expect("valid time strategy");

        let spec = Portfolio {
            name: "50/50".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
            strategies: vec![time_strat],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec![
            "2024-01-02",
            "2024-01-05", // before start_date -> no rebalance despite big drift
            "2024-01-10", // reaches start_date -> rebalance #1
            "2024-01-25", // only 15 days after start_date -> no rebalance
            "2024-02-12", // crosses 2024-01-10 + 30d (2024-02-09) -> rebalance #2
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let spy_prices = [100.0, 150.0, 150.0, 200.0, 200.0];
        let gldm_prices = [100.0, 100.0, 100.0, 100.0, 100.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let mut live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let mut triggered_dates = Vec::new();

        for day_index in 1..dates.len() {
            let ctx = MarketContext {
                day_index,
                dates: &dates,
                sim_start_index: 0,
                prices_by_ticker: &map,
                valuation_prices_by_ticker: &map,
                risk_free_rate_pct: 4.36,
            };
            let p = day_prices(&map, day_index);
            let (planned, plan) = apply_strategies_recursive(live, &ctx);
            let after = plan
                .execute(&planned, &p, &dates[day_index])
                .expect("rebal");
            let trades =
                Account::diff_trades(&planned, &after, &p, &dates[day_index]).expect("diff");
            if !trades.is_empty() {
                triggered_dates.push(dates[day_index].clone());
            }
            live = after;
        }

        assert_eq!(triggered_dates, vec!["2024-01-10", "2024-02-12"]);
    }

    #[test]
    fn time_based_rebalance_cadences_trigger_on_calendar_boundaries() {
        let dates: Vec<String> = vec![
            "2024-01-31",
            "2024-02-01", // new month
            "2024-02-15", // same month
            "2024-04-01", // new month + new quarter
            "2024-04-15", // same month + same quarter
            "2025-01-02", // new month + new quarter + new year
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let triggered_for = |cadence: RebalanceCadence| -> Vec<String> {
            (0..dates.len())
                .filter(|&i| should_trigger_cadence_rebalance(cadence, i, &dates))
                .map(|i| dates[i].clone())
                .collect()
        };

        assert_eq!(triggered_for(RebalanceCadence::Daily), dates[1..].to_vec());
        assert_eq!(
            triggered_for(RebalanceCadence::Monthly),
            vec!["2024-02-01", "2024-04-01", "2025-01-02"]
        );
        assert_eq!(
            triggered_for(RebalanceCadence::Quarterly),
            vec!["2024-04-01", "2025-01-02"]
        );
        assert_eq!(triggered_for(RebalanceCadence::Yearly), vec!["2025-01-02"]);
    }

    #[test]
    fn validate_rejects_invalid_risk_parity_and_vol_targeting_configs() {
        let bad_rp = Strategy::RiskParity {
            name: "Short".to_string(),
            vol_lookback_days: 3,
            check_frequency: TrendRebalanceFreq::Weekly,
        };
        assert!(bad_rp.validate().is_err());

        let bad_vt_vol = Strategy::VolatilityTargeting {
            name: "Zero Vol".to_string(),
            target_vol_pct: 0.0,
            vol_lookback_days: 20,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Weekly,
        };
        assert!(bad_vt_vol.validate().is_err());

        let bad_vt_lookback = Strategy::VolatilityTargeting {
            name: "Too Short".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 2,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Weekly,
        };
        assert!(bad_vt_lookback.validate().is_err());
    }

    #[test]
    fn risk_parity_weights_inversely_to_realized_volatility() {
        let rp = Strategy::RiskParity {
            name: "Risk Parity 10d".to_string(),
            vol_lookback_days: 10,
            check_frequency: TrendRebalanceFreq::Daily,
        }
        .validate()
        .expect("valid risk parity");

        let spec = Portfolio {
            name: "Equal Start".to_string(),
            slices: vec![ticker_slice("LOWV", 50.0), ticker_slice("HIV", 50.0)],
            strategies: vec![rp],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = (1..=12).map(|d| format!("2024-01-{d:02}")).collect();
        // LOWV oscillates ±0.5%, HIV oscillates ±3.0% (~6x higher vol)
        let mut lowv = vec![100.0];
        let mut hiv = vec![100.0];
        for i in 1..dates.len() {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            lowv.push(lowv[i - 1] * (1.0 + sign * 0.005));
            hiv.push(hiv[i - 1] * (1.0 + sign * 0.03));
        }

        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("LOWV".to_string(), &lowv);
        map.insert("HIV".to_string(), &hiv);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 11,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.0,
        };

        let (out_a, plan_a) = apply_strategies_recursive(live.clone(), &ctx);
        let (out_b, plan_b) = apply_strategies_recursive(live, &ctx);
        assert_eq!((&out_a, &plan_a), (&out_b, &plan_b));

        let w_low = out_a.holdings[0].active_target_weight;
        let w_hi = out_a.holdings[1].active_target_weight;
        assert!((w_low + w_hi - 1.0).abs() < 1e-9);
        // ~6x lower vol -> ~6/(6+1) ≈ 85.7% weight in LOWV
        assert!(w_low > 0.80 && w_low < 0.90, "expected ~0.857, got {w_low}");
        assert!(w_hi > 0.10 && w_hi < 0.20, "expected ~0.143, got {w_hi}");
    }

    #[test]
    fn vol_targeting_scales_with_margin_leverage_and_does_not_feedback_decay() {
        let vt_lever = Strategy::VolatilityTargeting {
            name: "Vol Target 15%".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Daily,
        }
        .validate()
        .expect("valid vt");
        let max_lev = Strategy::Leverage {
            name: "Max Leverage 2x".to_string(),
            mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
            borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: 0.0 },
        }
        .validate()
        .expect("valid max lev");

        let spec = Portfolio {
            name: "Calm Bond".to_string(),
            slices: vec![ticker_slice("BOND", 100.0)],
            strategies: vec![vt_lever, max_lev],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = (1..=12).map(|d| format!("2024-01-{d:02}")).collect();
        // ~0.2% daily std -> ~3.2% annualized vol -> 15% / 3.2% > 2.0x -> capped at 2.0x leverage
        let mut bond = vec![100.0];
        for i in 1..dates.len() {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            bond.push(bond[i - 1] * (1.0 + sign * 0.002));
        }

        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("BOND".to_string(), &bond);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 11,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 5.0,
        };

        let (planned, plan) = apply_strategies_recursive(live, &ctx);
        assert!((planned.holdings[0].active_target_weight - 2.0).abs() < 1e-6);
        assert!((planned.cash_target_weight + 1.0).abs() < 1e-6);

        let p11 = day_prices(&map, 11);
        let after = plan.execute(&planned, &p11, &dates[11]).expect("rebal");
        let equity_before = after.total_value(&p11, &dates[11]).expect("val");
        assert!(after.cash < -9_000.0, "margin loan should be negative cash");
        let cash_before = after.cash;
        let after = after.accrue_cash(0.05 / 252.0);
        assert!(
            after.cash < cash_before,
            "margin loan should accrue financing cost"
        );
        assert!(after.total_value(&p11, &dates[11]).expect("val") < equity_before);

        // Now verify high-vol de-levering does NOT compound-decay across consecutive check days
        let vt_delever = Strategy::VolatilityTargeting {
            name: "Vol Target 10%".to_string(),
            target_vol_pct: 10.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Daily,
        }
        .validate()
        .expect("valid vt");
        let hi_spec = Portfolio {
            name: "Wild Stock".to_string(),
            slices: vec![ticker_slice("WILD", 100.0)],
            strategies: vec![vt_delever],
        }
        .validate()
        .expect("valid");
        let mut wild = vec![100.0];
        for i in 1..dates.len() {
            let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            wild.push(wild[i - 1] * (1.0 + sign * 0.02)); // ~31.7% ann vol -> ~0.31x weight
        }
        let mut wild_map: BTreeMap<String, &[f64]> = BTreeMap::new();
        wild_map.insert("WILD".to_string(), &wild);
        let wp0 = day_prices(&wild_map, 0);
        let wlive = Account::from_portfolio(&hi_spec, 10_000.0, &wp0, &dates[0]).expect("init");
        let wctx = MarketContext {
            day_index: 11,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &wild_map,
            valuation_prices_by_ticker: &wild_map,
            risk_free_rate_pct: 4.0,
        };
        let (pass1, _) = apply_strategies_recursive(wlive, &wctx);
        let w1 = pass1.holdings[0].active_target_weight;
        let (pass2, _) = apply_strategies_recursive(pass1, &wctx);
        let w2 = pass2.holdings[0].active_target_weight;
        assert!(w1 > 0.20 && w1 < 0.45, "expected ~0.31, got {w1}");
        assert!(
            (w1 - w2).abs() < 1e-9,
            "second pass must not feedback-decay: w1={w1}, w2={w2}"
        );
    }

    #[test]
    fn prometheus_pipeline_risk_parity_trend_and_breadth_vol_target_composes() {
        let rp = Strategy::RiskParity {
            name: "RP".to_string(),
            vol_lookback_days: 10,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let trend = Strategy::TrendFollowing {
            name: "Trend".to_string(),
            fast_lookback_days: 2,
            slow_lookback_days: 6,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        };
        let vt_breadth = Strategy::VolatilityTargeting {
            name: "VT Breadth".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let vt_fixed = Strategy::VolatilityTargeting {
            name: "VT Fixed".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::Fixed,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let max_lev = Strategy::Leverage {
            name: "Max Leverage 3x".to_string(),
            mode: LeverageMode::MaxLeverage { max_leverage: 3.0 },
            borrow_rate: BorrowRate::default(),
        };

        let spec_breadth = Portfolio {
            name: "Prometheus".to_string(),
            slices: vec![ticker_slice("UP", 50.0), ticker_slice("DOWN", 50.0)],
            strategies: vec![rp.clone(), trend.clone(), vt_breadth, max_lev.clone()],
        }
        .validate()
        .expect("valid");
        let spec_fixed = Portfolio {
            name: "Prometheus Fixed".to_string(),
            slices: vec![ticker_slice("UP", 50.0), ticker_slice("DOWN", 50.0)],
            strategies: vec![rp, trend, vt_fixed, max_lev],
        }
        .validate()
        .expect("valid");

        let dates: Vec<String> = (1..=12).map(|d| format!("2024-01-{d:02}")).collect();
        // UP climbs with modest volatility (~15% ann vol); DOWN steadily falls
        let up = [
            100.0, 101.5, 100.8, 102.3, 101.6, 103.2, 102.5, 104.1, 103.4, 105.0, 104.3, 106.0,
        ];
        let down = [
            100.0, 99.0, 98.5, 97.0, 96.2, 95.0, 94.1, 93.0, 92.2, 91.0, 90.2, 89.0,
        ];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("UP".to_string(), &up);
        map.insert("DOWN".to_string(), &down);

        let p0 = day_prices(&map, 0);
        let ctx = MarketContext {
            day_index: 11,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.0,
        };

        let (out_breadth, _) = apply_strategies_recursive(
            Account::from_portfolio(&spec_breadth, 10_000.0, &p0, &dates[0]).expect("init"),
            &ctx,
        );
        let (out_fixed, _) = apply_strategies_recursive(
            Account::from_portfolio(&spec_fixed, 10_000.0, &p0, &dates[0]).expect("init"),
            &ctx,
        );

        // DOWN is flat (0%) in both; UP gets exactly half the weight under breadth scaling (breadth = 0.5)
        assert!(out_breadth.holdings[1].active_target_weight.abs() < 1e-9);
        assert!(out_fixed.holdings[1].active_target_weight.abs() < 1e-9);
        let up_breadth = out_breadth.holdings[0].active_target_weight;
        let up_fixed = out_fixed.holdings[0].active_target_weight;
        assert!(up_breadth > 0.1);
        assert!(
            ((up_fixed / up_breadth) - 2.0).abs() < 1e-6,
            "expected fixed/breadth ratio 2.0, got {} ({up_fixed} vs {up_breadth})",
            up_fixed / up_breadth
        );
    }

    #[test]
    fn prometheus_multi_day_regime_cycle_preserves_base_weights_and_avoids_leverage_compounding() {
        let rp = Strategy::RiskParity {
            name: "RP 10d".to_string(),
            vol_lookback_days: 10,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let trend = Strategy::TrendFollowing {
            name: "Trend 2d/6d".to_string(),
            fast_lookback_days: 2,
            slow_lookback_days: 6,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        };
        let vt = Strategy::VolatilityTargeting {
            name: "VT 15%".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let max_lev = Strategy::Leverage {
            name: "Max Leverage 3x".to_string(),
            mode: LeverageMode::MaxLeverage { max_leverage: 3.0 },
            borrow_rate: BorrowRate::default(),
        };

        let spec = Portfolio {
            name: "Prometheus Multi-Day".to_string(),
            slices: vec![ticker_slice("CALM", 50.0), ticker_slice("CYCLICAL", 50.0)],
            strategies: vec![rp, trend, vt, max_lev],
        }
        .validate()
        .expect("valid prometheus spec");

        // 30 consecutive trading days across 3 market regimes:
        //   Days  0..=14 (Phase 1): Both CALM (low vol) and CYCLICAL (higher vol) trend up
        //   Days 15..=21 (Phase 2): CYCLICAL enters a sharp downtrend while CALM keeps rising
        //   Days 22..=29 (Phase 3): CYCLICAL recovers into a sustained uptrend
        let dates: Vec<String> = (1..=30).map(|d| format!("2024-01-{d:02}")).collect();
        let mut calm = vec![100.0];
        let mut cyclical = vec![100.0];
        for i in 1..dates.len() {
            let calm_ret = if i % 2 == 0 { 0.005 } else { -0.001 };
            calm.push(calm[i - 1] * (1.0 + calm_ret));

            let cyc_ret = if i <= 14 {
                if i % 2 == 0 { 0.018 } else { -0.010 }
            } else if i <= 21 {
                if i % 2 == 0 { -0.020 } else { -0.008 }
            } else if i % 2 == 0 {
                0.025
            } else {
                0.005
            };
            cyclical.push(cyclical[i - 1] * (1.0 + cyc_ret));
        }

        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("CALM".to_string(), &calm);
        map.insert("CYCLICAL".to_string(), &cyclical);

        let p0 = day_prices(&map, 0);
        let mut live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        let mut phase1_day14 = None;
        let mut phase1_day14_reapplied = None;
        let mut phase2_day21 = None;

        for day_index in 1..dates.len() {
            let ctx = MarketContext {
                day_index,
                dates: &dates,
                sim_start_index: 0,
                prices_by_ticker: &map,
                valuation_prices_by_ticker: &map,
                risk_free_rate_pct: 4.0,
            };
            let (planned, plan) = apply_strategies_recursive(live, &ctx);

            if day_index == 14 {
                phase1_day14 = Some(planned.clone());
                // Re-running the full pipeline on the same day must be idempotent (no leverage compounding)
                phase1_day14_reapplied = Some(apply_strategies_recursive(planned.clone(), &ctx).0);
            }
            if day_index == 21 {
                phase2_day21 = Some(planned.clone());
            }

            let prices = day_prices(&map, day_index);
            live = plan
                .execute(&planned, &prices, &dates[day_index])
                .expect("rebal");
        }

        // Phase 1 (Day 14): Both trending up -> Risk Parity favors CALM, Vol Target levers > 100%
        let p1 = phase1_day14.expect("phase 1 snapshot");
        let p1_again = phase1_day14_reapplied.expect("phase 1 reapplied snapshot");
        assert!((p1.holdings[0].exposure_scale - 1.0).abs() < 1e-9);
        assert!((p1.holdings[1].exposure_scale - 1.0).abs() < 1e-9);
        assert!(
            p1.holdings[0].base_target_weight > p1.holdings[1].base_target_weight,
            "risk parity should give lower-vol CALM a larger base weight"
        );
        let p1_gross = p1.holdings[0].active_target_weight + p1.holdings[1].active_target_weight;
        assert!(
            p1_gross > 1.2,
            "vol targeting should lever diversified low-vol portfolio > 1.2x, got {p1_gross}"
        );
        assert!(
            p1.cash_target_weight < -0.2,
            "leverage above 100% should be funded by negative cash target (margin)"
        );
        assert!(
            (p1.holdings[0].active_target_weight - p1_again.holdings[0].active_target_weight).abs()
                < 1e-9
                && (p1.holdings[1].active_target_weight
                    - p1_again.holdings[1].active_target_weight)
                    .abs()
                    < 1e-9,
            "repeated vol-target application must not compound leverage from previous active_target_weight"
        );

        // Phase 2 (Day 21): CYCLICAL is flat (signal = 0, active = 0), yet base_target_weight stays intact
        let p2 = phase2_day21.expect("phase 2 snapshot");
        assert!((p2.holdings[0].exposure_scale - 1.0).abs() < 1e-9);
        assert!(p2.holdings[1].exposure_scale.abs() < 1e-9);
        assert!(
            p2.holdings[1].active_target_weight.abs() < 1e-9,
            "downtrending CYCLICAL should have 0% active weight"
        );
        assert!(
            p2.holdings[1].base_target_weight > 0.05,
            "3-weight separation must preserve CYCLICAL's base_target_weight ({}) while flat so it can re-enter",
            p2.holdings[1].base_target_weight
        );
        assert!(
            (p2.holdings[0].base_target_weight + p2.holdings[1].base_target_weight - 1.0).abs()
                < 1e-9
        );

        // Phase 3 (Day 29): CYCLICAL recovers into an uptrend and re-enters cleanly
        assert!((live.holdings[0].exposure_scale - 1.0).abs() < 1e-9);
        assert!((live.holdings[1].exposure_scale - 1.0).abs() < 1e-9);
        assert!(
            live.holdings[1].active_target_weight > 0.15,
            "CYCLICAL should re-enter once its trend turns positive again, got {}",
            live.holdings[1].active_target_weight
        );
        assert!(
            live.holdings[0].base_target_weight > live.holdings[1].base_target_weight,
            "risk parity ordering should still hold after recovery"
        );
    }

    #[test]
    fn strategies_execute_in_canonical_phase_order_regardless_of_attachment_order() {
        let dca = Strategy::Dca {
            name: "DCA".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 100.0,
            frequency: DcaFrequency::Monthly,
        };
        let rp = Strategy::RiskParity {
            name: "RP".to_string(),
            vol_lookback_days: 10,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let trend = Strategy::TrendFollowing {
            name: "Trend".to_string(),
            fast_lookback_days: 2,
            slow_lookback_days: 6,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        };
        let vt = Strategy::VolatilityTargeting {
            name: "VT".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Daily,
        };
        let drift = Strategy::DriftBandRebalance {
            name: "Drift 3%".to_string(),
            threshold_pct: 3.0,
        };

        // 1. Scrambled order in Portfolio::validate() normalizes into canonical phase order:
        //    CashFlow -> BaseAllocation -> SignalOverlay -> RiskScaling -> RebalanceCheck
        let scrambled = Portfolio {
            name: "Scrambled".to_string(),
            slices: vec![ticker_slice("UP", 50.0), ticker_slice("DOWN", 50.0)],
            strategies: vec![
                drift.clone(),
                vt.clone(),
                trend.clone(),
                rp.clone(),
                dca.clone(),
            ],
        }
        .validate()
        .expect("valid scrambled spec");

        let names: Vec<&str> = scrambled.strategies.iter().map(Strategy::name).collect();
        assert_eq!(names, vec!["DCA", "RP", "Trend", "VT", "Drift 3%"]);

        // 2. Reversed Prometheus [VT, Trend, RP] produces the exact same target weights as [RP, Trend, VT]
        let canonical_prom = Portfolio {
            name: "Prometheus".to_string(),
            slices: vec![ticker_slice("UP", 50.0), ticker_slice("DOWN", 50.0)],
            strategies: vec![rp.clone(), trend.clone(), vt.clone()],
        }
        .validate()
        .expect("valid canonical");

        let reversed_prom = Portfolio {
            name: "Prometheus".to_string(),
            slices: vec![ticker_slice("UP", 50.0), ticker_slice("DOWN", 50.0)],
            strategies: vec![vt, trend, rp],
        }
        .validate()
        .expect("valid reversed");

        let dates: Vec<String> = (1..=12).map(|d| format!("2024-01-{d:02}")).collect();
        let up = [
            100.0, 101.5, 100.8, 102.3, 101.6, 103.2, 102.5, 104.1, 103.4, 105.0, 104.3, 106.0,
        ];
        let down = [
            100.0, 99.0, 98.5, 97.0, 96.2, 95.0, 94.1, 93.0, 92.2, 91.0, 90.2, 89.0,
        ];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("UP".to_string(), &up);
        map.insert("DOWN".to_string(), &down);

        let p0 = day_prices(&map, 0);
        let ctx = MarketContext {
            day_index: 11,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.0,
        };

        let out_canonical = apply_strategies_recursive(
            Account::from_portfolio(&canonical_prom, 10_000.0, &p0, &dates[0]).expect("init"),
            &ctx,
        );
        let out_reversed = apply_strategies_recursive(
            Account::from_portfolio(&reversed_prom, 10_000.0, &p0, &dates[0]).expect("init"),
            &ctx,
        );

        assert_eq!(out_canonical, out_reversed);
    }

    #[test]
    fn dca_water_fills_most_underweight_slice_first_then_equalized_slices_then_all_at_target() {
        let dates: Vec<String> = vec!["2024-01-31", "2024-02-01"]
            .into_iter()
            .map(String::from)
            .collect();
        // Initial $10,000 at 50/40/10 -> A=$5000, B=$4000, C=$1000.
        // On 2024-02-01: A=$4800 (r=9600), B=$4400 (r=11000), C=$900 (r=9000, most underweight).
        let a_prices = [100.0, 96.0];
        let b_prices = [100.0, 110.0];
        let c_prices = [100.0, 90.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("A".to_string(), &a_prices);
        map.insert("B".to_string(), &b_prices);
        map.insert("C".to_string(), &c_prices);
        let p0 = day_prices(&map, 0);
        let p1 = day_prices(&map, 1);
        let ctx = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let run_case = |amount: f64| {
            let dca = Strategy::Dca {
                name: format!("Monthly +${amount}"),
                direction: CashFlowDirection::Contribute,
                amount,
                frequency: DcaFrequency::Monthly,
            }
            .validate()
            .expect("valid dca");
            let spec = Portfolio {
                name: "WaterFill".to_string(),
                slices: vec![
                    ticker_slice("A", 50.0),
                    ticker_slice("B", 40.0),
                    ticker_slice("C", 10.0),
                ],
                strategies: vec![dca],
            }
            .validate()
            .expect("valid spec");
            let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
            let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
            let triggers = plan.rebalance_triggers();
            let after = plan.execute(&planned, &p1, &dates[1]).expect("rebalance");
            let trades = Account::diff_trades(&live, &after, &p1, &dates[1]).expect("diff");
            (after, trades, triggers)
        };

        // 1) Small deposit ($40): goes 100% into most-underweight C (r=9000 < r_A=9600)
        let (_small_p, small_trades, small_triggers) = run_case(40.0);
        assert!(small_triggers.is_empty());
        assert_eq!(small_trades.len(), 1);
        assert_eq!(small_trades[0].ticker, "C");
        assert_eq!(small_trades[0].side, TradeSide::Buy);
        assert!((small_trades[0].dollar_amount - 40.0).abs() < 1e-6);

        // 2) Medium deposit ($360): $60 lifts C to r=9600 (matching A), then $300 splits 50:10
        //    ($250 to A, $50 to C -> total A=+$250, B=$0, C=+$110).
        let (_med_p, medium_trades, medium_triggers) = run_case(360.0);
        assert!(medium_triggers.is_empty());
        assert!(medium_trades.iter().all(|t| t.side == TradeSide::Buy));
        let buy_of = |trades: &[crate::portfolio::Trade], sym: &str| {
            trades
                .iter()
                .find(|t| t.ticker == sym)
                .map_or(0.0, |t| t.dollar_amount)
        };
        assert!((buy_of(&medium_trades, "A") - 250.0).abs() < 1e-6);
        assert!((buy_of(&medium_trades, "B") - 0.0).abs() < 1e-6);
        assert!((buy_of(&medium_trades, "C") - 110.0).abs() < 1e-6);

        // 3) Large deposit ($1,900): $900 brings A (+$700) & C (+$200) up to B's level (r=11000),
        //    then remaining $1,000 deploys at exact 50/40/10 -> final values $6000 / $4800 / $1200.
        let (large_p, large_trades, large_triggers) = run_case(1_900.0);
        assert!(large_triggers.is_empty());
        assert!(large_trades.iter().all(|t| t.side == TradeSide::Buy));
        assert!((buy_of(&large_trades, "A") - 1_200.0).abs() < 1e-6);
        assert!((buy_of(&large_trades, "B") - 400.0).abs() < 1e-6);
        assert!((buy_of(&large_trades, "C") - 300.0).abs() < 1e-6);
        let weights = large_p.leaf_weights_pct(&p1, &dates[1]).expect("weights");
        assert!((weights["A"] - 50.0).abs() < 1e-6);
        assert!((weights["B"] - 40.0).abs() < 1e-6);
        assert!((weights["C"] - 10.0).abs() < 1e-6);
    }

    #[test]
    fn dca_withdrawal_drains_most_overweight_slice_first_before_selling_others() {
        let dca_out = Strategy::Dca {
            name: "Monthly -$1.5k".to_string(),
            direction: CashFlowDirection::Withdraw,
            amount: 1_500.0,
            frequency: DcaFrequency::Monthly,
        }
        .validate()
        .expect("valid dca");

        let spec = Portfolio {
            name: "Smart Withdraw".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("GLDM", 50.0)],
            strategies: vec![dca_out],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-31", "2024-02-01"]
            .into_iter()
            .map(String::from)
            .collect();
        // SPY rises to $6,000 (overweight), GLDM stays $4,000 -> -$1,500 should sell SPY only.
        let spy_prices = [100.0, 120.0];
        let gldm_prices = [100.0, 80.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let p1 = day_prices(&map, 1);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
        let triggers = plan.rebalance_triggers();
        let after = plan.execute(&planned, &p1, &dates[1]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, &dates[1]).expect("diff");
        assert!(triggers.is_empty());
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].ticker, "SPY");
        assert_eq!(trades[0].side, TradeSide::Sell);
        assert!((trades[0].dollar_amount - 1_500.0).abs() < 1e-6);
    }

    #[test]
    fn dca_water_filling_heals_drift_and_prevents_unnecessary_drift_band_rebalance() {
        let dca_in = Strategy::Dca {
            name: "Monthly +$600".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 600.0,
            frequency: DcaFrequency::Monthly,
        }
        .validate()
        .expect("valid dca");
        let drift = Strategy::DriftBandRebalance {
            name: "Drift ±3%".to_string(),
            threshold_pct: 3.0,
        }
        .validate()
        .expect("valid drift");

        let spec = Portfolio {
            name: "DCA Heals Drift".to_string(),
            slices: vec![ticker_slice("SPY", 60.0), ticker_slice("GLDM", 40.0)],
            strategies: vec![dca_in, drift],
        }
        .validate()
        .expect("valid spec");

        let dates: Vec<String> = vec!["2024-01-31", "2024-02-01"]
            .into_iter()
            .map(String::from)
            .collect();
        // Pre-DCA: SPY=$6,960 (63.5%), GLDM=$4,000 (36.5%) -> ±3.5% drift (would breach ±3% band!).
        // After +$600 water-filled into GLDM: SPY=$6,960 (60.2%), GLDM=$4,600 (39.8%) -> ±0.2% drift!
        let spy_prices = [100.0, 116.0];
        let gldm_prices = [100.0, 100.0];
        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("SPY".to_string(), &spy_prices);
        map.insert("GLDM".to_string(), &gldm_prices);

        let p0 = day_prices(&map, 0);
        let p1 = day_prices(&map, 1);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");
        let ctx = MarketContext {
            day_index: 1,
            dates: &dates,
            sim_start_index: 0,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.36,
        };

        let (planned, plan) = apply_strategies_recursive(live.clone(), &ctx);
        let triggers = plan.rebalance_triggers();
        let after = plan.execute(&planned, &p1, &dates[1]).expect("rebalance");
        let trades = Account::diff_trades(&live, &after, &p1, &dates[1]).expect("diff");

        // No drift-band rebalance triggered and zero taxable SPY sells!
        assert!(
            triggers.is_empty(),
            "DCA water-filling should have healed drift below ±3%, got {:?}",
            triggers
        );
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].ticker, "GLDM");
        assert_eq!(trades[0].side, TradeSide::Buy);
        assert!((trades[0].dollar_amount - 600.0).abs() < 1e-6);
    }

    #[test]
    fn per_slice_trend_strategies_run_independently_and_propagate_exposure_to_parent_vol_target() {
        let vt_sleeve = Portfolio {
            name: "VT".to_string(),
            slices: vec![ticker_slice("VT", 100.0)],
            strategies: vec![
                Strategy::TrendFollowing {
                    name: "Trend 5/20d Monthly".to_string(),
                    fast_lookback_days: 5,
                    slow_lookback_days: 20,
                    check_frequency: TrendRebalanceFreq::Monthly,
                    cash_ticker: None,
                }
                .validate()
                .expect("valid vt trend"),
            ],
        };
        let gldm_sleeve = Portfolio {
            name: "GLDM".to_string(),
            slices: vec![ticker_slice("GLDM", 100.0)],
            strategies: vec![
                Strategy::TrendFollowing {
                    name: "Trend 3/10d Weekly".to_string(),
                    fast_lookback_days: 3,
                    slow_lookback_days: 10,
                    check_frequency: TrendRebalanceFreq::Weekly,
                    cash_ticker: None,
                }
                .validate()
                .expect("valid gldm trend"),
            ],
        };
        let ibit_sleeve = Portfolio {
            name: "IBIT".to_string(),
            slices: vec![ticker_slice("IBIT", 100.0)],
            strategies: vec![
                Strategy::TrendFollowing {
                    name: "Trend 2/5d Daily".to_string(),
                    fast_lookback_days: 2,
                    slow_lookback_days: 5,
                    check_frequency: TrendRebalanceFreq::Daily,
                    cash_ticker: None,
                }
                .validate()
                .expect("valid ibit trend"),
            ],
        };
        let parent_vol = Strategy::VolatilityTargeting {
            name: "Vol Target 15%".to_string(),
            target_vol_pct: 15.0,
            vol_lookback_days: 10,
            target_mode: VolTargetMode::BreadthScaled,
            check_frequency: TrendRebalanceFreq::Weekly,
        }
        .validate()
        .expect("valid vol target");

        let spec = Portfolio {
            name: "Multi-Timeframe Trend".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(vt_sleeve),
                    },
                    weight: 60.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(gldm_sleeve),
                    },
                    weight: 30.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(ibit_sleeve),
                    },
                    weight: 10.0,
                },
            ],
            strategies: vec![
                parent_vol,
                Strategy::Leverage {
                    name: "Max Leverage 2x".to_string(),
                    mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
                    borrow_rate: BorrowRate::default(),
                },
            ],
        }
        .validate()
        .expect("valid spec");

        // 30 weekday dates spanning multiple weeks (Mon..Fri)
        let mut dates = Vec::new();
        let mut d = NaiveDate::from_ymd_opt(2024, 1, 1).expect("date");
        while dates.len() < 30 {
            if d.weekday().num_days_from_monday() < 5 {
                dates.push(d.format("%Y-%m-%d").to_string());
            }
            d = d.succ_opt().expect("next date");
        }

        // VT and GLDM trend smoothly upward (with tiny oscillation so volatility is positive);
        // IBIT trends up until day 18, crashes through day 23 (risk-off on Mon day 20), then rebounds sharply on day 26 (mid-week, non-VolTarget day).
        let mut vt = Vec::with_capacity(30);
        let mut gldm = Vec::with_capacity(30);
        let mut ibit = Vec::with_capacity(30);
        for i in 0..30 {
            let wiggle = if i % 2 == 0 { 1.005 } else { 0.998 };
            vt.push(100.0 * (1.004_f64).powi(i) * wiggle);
            gldm.push(100.0 * (1.003_f64).powi(i) * (if i % 2 == 0 { 0.997 } else { 1.006 }));
            let ibit_val = if i <= 16 {
                100.0 * (1.01_f64).powi(i)
            } else if i <= 23 {
                100.0 * (1.01_f64).powi(16) * (0.93_f64).powi(i - 16)
            } else {
                100.0 * (1.01_f64).powi(16) * (0.93_f64).powi(7) * (1.20_f64).powi(i - 23)
            };
            ibit.push(ibit_val);
        }

        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("VT".to_string(), &vt);
        map.insert("GLDM".to_string(), &gldm);
        map.insert("IBIT".to_string(), &ibit);

        let p0 = day_prices(&map, 0);
        let mut live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        // Advance through day 20 (Monday: Weekly VolTarget runs while IBIT 2/5d Daily is risk-off)
        for day_idx in 1..=20 {
            let ctx = MarketContext {
                day_index: day_idx,
                sim_start_index: 0,
                dates: &dates,
                prices_by_ticker: &map,
                valuation_prices_by_ticker: &map,
                risk_free_rate_pct: 4.0,
            };
            let (planned, plan) = apply_strategies_recursive(live, &ctx);
            let dp = day_prices(&map, day_idx);
            live = if plan.needs_rebalance() {
                plan.execute(&planned, &dp, &dates[day_idx])
                    .expect("execute")
            } else {
                planned
            };
        }

        // On day 20, IBIT is risk-off -> parent VolTarget must set IBIT active_target_weight to 0
        // and reflect 2/3 breadth (not 3/3) so IBIT has 0 shares.
        assert!(
            live.holdings[2].active_target_weight.abs() < 1e-9,
            "parent VolTarget should exclude risk-off IBIT sub-portfolio, got active_target_weight={}",
            live.holdings[2].active_target_weight
        );
        let weights_day20 = live
            .leaf_weights_pct(&day_prices(&map, 20), &dates[20])
            .expect("weights");
        assert!(
            weights_day20.get("IBIT").copied().unwrap_or(0.0) < 0.01,
            "IBIT should be 0% when its slice trend is risk-off, got {:?}",
            weights_day20
        );
        assert!(weights_day20["VT"] > 20.0 && weights_day20["GLDM"] > 10.0);

        // Advance through day 27 (mid-week Wednesday/Thursday after IBIT rebounds sharply):
        // IBIT's daily trend turns back ON even though Weekly VolTarget didn't fire on that mid-week day,
        // so IBIT must re-enter rather than staying stranded at $0.
        for day_idx in 21..=27 {
            let ctx = MarketContext {
                day_index: day_idx,
                sim_start_index: 0,
                dates: &dates,
                prices_by_ticker: &map,
                valuation_prices_by_ticker: &map,
                risk_free_rate_pct: 4.0,
            };
            let (planned, plan) = apply_strategies_recursive(live, &ctx);
            let dp = day_prices(&map, day_idx);
            live = if plan.needs_rebalance() {
                plan.execute(&planned, &dp, &dates[day_idx])
                    .expect("execute")
            } else {
                planned
            };
        }

        let weights_day27 = live
            .leaf_weights_pct(&day_prices(&map, 27), &dates[27])
            .expect("weights");
        assert!(
            weights_day27.get("IBIT").copied().unwrap_or(0.0) > 5.0,
            "IBIT should re-enter on mid-week trend recovery, got {:?}",
            weights_day27
        );
    }

    #[test]
    fn parent_trend_following_respects_per_slice_trend_override() {
        let ibit_override = Portfolio {
            name: "IBIT".to_string(),
            slices: vec![ticker_slice("IBIT", 100.0)],
            strategies: vec![
                Strategy::TrendFollowing {
                    name: "Trend 2/4d Daily".to_string(),
                    fast_lookback_days: 2,
                    slow_lookback_days: 4,
                    check_frequency: TrendRebalanceFreq::Daily,
                    cash_ticker: None,
                }
                .validate()
                .expect("valid ibit trend"),
            ],
        };
        let parent_trend = Strategy::TrendFollowing {
            name: "Trend 5/15d Daily".to_string(),
            fast_lookback_days: 5,
            slow_lookback_days: 15,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }
        .validate()
        .expect("valid parent trend");

        let spec = Portfolio {
            name: "Parent + Slice Override".to_string(),
            slices: vec![
                ticker_slice("VT", 70.0),
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(ibit_override),
                    },
                    weight: 30.0,
                },
            ],
            strategies: vec![parent_trend],
        }
        .validate()
        .expect("valid spec");

        let mut dates = Vec::new();
        let mut d = NaiveDate::from_ymd_opt(2024, 1, 2).expect("date");
        while dates.len() < 20 {
            if d.weekday().num_days_from_monday() < 5 {
                dates.push(d.format("%Y-%m-%d").to_string());
            }
            d = d.succ_opt().expect("next date");
        }

        // Both VT and IBIT fall from 100 -> 60 over days 0..=15.
        // On days 16..=19: VT keeps falling (58..52 -> risk-off on parent 5/15d),
        // while IBIT rebounds 60 -> 70 (UP over 2d & 4d, still DOWN vs day 4 (90) on parent 15d).
        let mut vt = Vec::with_capacity(20);
        let mut ibit = Vec::with_capacity(20);
        for i in 0..20 {
            if i <= 15 {
                let v = 100.0 - (i as f64) * 2.5;
                vt.push(v);
                ibit.push(v);
            } else {
                vt.push(60.0 - ((i - 15) as f64) * 2.0);
                ibit.push(60.0 + ((i - 15) as f64) * 2.5);
            }
        }

        let mut map: BTreeMap<String, &[f64]> = BTreeMap::new();
        map.insert("VT".to_string(), &vt);
        map.insert("IBIT".to_string(), &ibit);

        let p0 = day_prices(&map, 0);
        let live = Account::from_portfolio(&spec, 10_000.0, &p0, &dates[0]).expect("init");

        let ctx = MarketContext {
            day_index: 19,
            sim_start_index: 0,
            dates: &dates,
            prices_by_ticker: &map,
            valuation_prices_by_ticker: &map,
            risk_free_rate_pct: 4.0,
        };
        let (planned, plan) = apply_strategies_recursive(live, &ctx);
        let dp = day_prices(&map, 19);
        let after = plan.execute(&planned, &dp, &dates[19]).expect("execute");
        let weights = after.leaf_weights_pct(&dp, &dates[19]).expect("weights");

        // VT follows parent 5/15d trend -> risk-off (0%)
        assert!(
            weights.get("VT").copied().unwrap_or(0.0) < 0.01,
            "VT should be 0% under parent trend, got {:?}",
            weights
        );
        // IBIT overrides with 2/4d trend -> fully invested (~30% of total portfolio, NOT halved by parent 15d)
        assert!(
            (weights.get("IBIT").copied().unwrap_or(0.0) - 30.0).abs() < 2.0,
            "IBIT slice override (2/4d UP) must not be clobbered by parent 5/15d trend, got {:?}",
            weights
        );
    }

    #[test]
    fn invariant_value_conservation_and_netted_trade_accounting_across_all_strategies() {
        use crate::test_support::{
            TestMarket, calendar_rebalance, dca_contribute, dca_withdraw, drift_band, portfolio,
            risk_parity, trend_following, vol_targeting,
        };
        use std::collections::HashSet;

        // 30-day multi-regime market: uptrend -> crash -> sharp rebound across 4 distinct assets
        let mut vt = Vec::with_capacity(30);
        let mut gldm = Vec::with_capacity(30);
        let mut ibit = Vec::with_capacity(30);
        let mut dbmf = Vec::with_capacity(30);
        for i in 0..30 {
            let wiggle = if i % 2 == 0 { 1.007 } else { 0.996 };
            vt.push(100.0 * (1.003_f64).powi(i) * wiggle);
            gldm.push(100.0 * (1.002_f64).powi(i) * (if i % 2 == 0 { 0.995 } else { 1.008 }));
            let ibit_val = if i <= 12 {
                100.0 * (1.015_f64).powi(i)
            } else if i <= 21 {
                100.0 * (1.015_f64).powi(12) * (0.92_f64).powi(i - 12)
            } else {
                100.0 * (1.015_f64).powi(12) * (0.92_f64).powi(9) * (1.14_f64).powi(i - 21)
            };
            ibit.push(ibit_val);
            dbmf.push(50.0 * (if i % 3 == 0 { 1.012 } else { 0.996_f64 }).powi(i));
        }

        let market = TestMarket::weekdays("2024-01-01", 30)
            .with_prices("VT", vt)
            .with_prices("GLDM", gldm)
            .with_prices("IBIT", ibit)
            .with_prices("DBMF", dbmf);

        let sleeve_a = portfolio("Sleeve A")
            .ticker("VT", 50.0)
            .ticker("GLDM", 50.0)
            .strategy(drift_band(3.0))
            .build();
        let sleeve_b = portfolio("Sleeve B")
            .ticker("GLDM", 50.0)
            .ticker("DBMF", 50.0)
            .strategy(drift_band(3.0))
            .build();

        let scenarios = vec![
            portfolio("Flat Drift")
                .ticker("VT", 60.0)
                .ticker("GLDM", 40.0)
                .strategy(drift_band(3.0))
                .build(),
            portfolio("Overlapping Sleeves")
                .sub(sleeve_a, 50.0)
                .sub(sleeve_b, 50.0)
                .strategy(drift_band(3.0))
                .build(),
            portfolio("Prometheus Full")
                .ticker("VT", 50.0)
                .ticker("GLDM", 30.0)
                .ticker("IBIT", 20.0)
                .strategies([
                    risk_parity(10, TrendRebalanceFreq::Weekly),
                    trend_following(3, 8, TrendRebalanceFreq::Weekly),
                    vol_targeting(
                        15.0,
                        10,
                        VolTargetMode::BreadthScaled,
                        TrendRebalanceFreq::Weekly,
                    ),
                    Strategy::Leverage {
                        name: "Max Leverage 2x".to_string(),
                        mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
                        borrow_rate: BorrowRate::default(),
                    },
                    drift_band(3.0),
                ])
                .build(),
            portfolio("Per-Slice Multi-TF + VolTarget")
                .ticker_with_strategies(
                    "VT",
                    60.0,
                    vec![trend_following(5, 15, TrendRebalanceFreq::Monthly)],
                )
                .ticker_with_strategies(
                    "GLDM",
                    30.0,
                    vec![trend_following(3, 10, TrendRebalanceFreq::Weekly)],
                )
                .ticker_with_strategies(
                    "IBIT",
                    10.0,
                    vec![trend_following(2, 5, TrendRebalanceFreq::Daily)],
                )
                .strategy(vol_targeting(
                    15.0,
                    10,
                    VolTargetMode::BreadthScaled,
                    TrendRebalanceFreq::Weekly,
                ))
                .strategy(Strategy::Leverage {
                    name: "Max Leverage 2x".to_string(),
                    mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
                    borrow_rate: BorrowRate::default(),
                })
                .build(),
            portfolio("DCA In + Drift")
                .ticker("VT", 60.0)
                .ticker("IBIT", 40.0)
                .strategies([dca_contribute(500.0, DcaFrequency::Weekly), drift_band(3.0)])
                .build(),
            portfolio("DCA Out + Calendar")
                .ticker("VT", 50.0)
                .ticker("GLDM", 50.0)
                .strategies([
                    dca_withdraw(400.0, DcaFrequency::Weekly),
                    calendar_rebalance(RebalanceCadence::Monthly),
                ])
                .build(),
        ];

        for spec in &scenarios {
            let mut account = market.init_account(spec, 10_000.0);
            for day_idx in 1..market.dates.len() {
                let pre_day_val = account
                    .total_value(&market.prices_on(day_idx), &market.dates[day_idx])
                    .expect("pre_day_val");
                let out = market.step_day(account, day_idx);

                let planned_val = out
                    .planned
                    .total_value(&out.prices, &out.date)
                    .expect("planned_val");
                let after_val = out
                    .after
                    .total_value(&out.prices, &out.date)
                    .expect("after_val");

                // Invariant 1: Planning only changes total value by external cash_flow.
                assert!(
                    (planned_val - (pre_day_val + out.cash_flow)).abs() < 1e-6,
                    "[{}] day {} value mismatch after planning: pre={pre_day_val}, flow={}, planned={planned_val}",
                    spec.name,
                    out.date,
                    out.cash_flow
                );

                // Invariant 2: Executing DayTradePlan strictly conserves total account value.
                assert!(
                    (after_val - planned_val).abs() < 1e-6,
                    "[{}] day {} execution violated conservation of value: planned={planned_val}, after={after_val}",
                    spec.name,
                    out.date
                );

                // Invariant 3: Netted trades contain at most one entry per ticker (zero crossing trades).
                let mut seen_tickers = HashSet::new();
                let mut net_trade_spend = 0.0_f64;
                for trade in &out.trades {
                    assert!(
                        seen_tickers.insert(trade.ticker.as_str()),
                        "[{}] day {} emitted duplicate trade for {}",
                        spec.name,
                        out.date,
                        trade.ticker
                    );
                    match trade.side {
                        TradeSide::Buy => net_trade_spend += trade.dollar_amount,
                        TradeSide::Sell => net_trade_spend -= trade.dollar_amount,
                    }
                }

                // Invariant 4: Net cash spent on trades equals exact cash decrease across the tree.
                let cash_delta = out.after.total_cash() - out.planned.total_cash();
                assert!(
                    (net_trade_spend + cash_delta).abs() < 1e-5,
                    "[{}] day {} trade/cash imbalance: net_spend={net_trade_spend}, cash_delta={cash_delta}",
                    spec.name,
                    out.date
                );

                // Invariant 5: Every rebalance trigger carries a non-empty label.
                for trigger in &out.triggers {
                    assert!(
                        !trigger.label().is_empty(),
                        "[{}] day {} emitted empty trigger label",
                        spec.name,
                        out.date
                    );
                }

                account = out.after;
            }
        }
    }

    #[test]
    fn invariant_strategy_evaluation_is_idempotent_and_attachment_order_independent() {
        use crate::test_support::{
            TestMarket, drift_band, portfolio, risk_parity, trend_following, vol_targeting,
        };

        let mut vt = Vec::with_capacity(20);
        let mut ibit = Vec::with_capacity(20);
        for i in 0..20 {
            vt.push(100.0 * (1.005_f64).powi(i) * (if i % 2 == 0 { 1.004 } else { 0.997 }));
            let ibit_p = if i < 12 {
                100.0 * (1.01_f64).powi(i)
            } else {
                100.0 * (1.01_f64).powi(12) * (0.94_f64).powi(i - 12)
            };
            ibit.push(ibit_p);
        }
        let market = TestMarket::weekdays("2024-01-01", 20)
            .with_prices("VT", vt)
            .with_prices("IBIT", ibit);

        let canonical_strats = vec![
            risk_parity(10, TrendRebalanceFreq::Daily),
            trend_following(2, 6, TrendRebalanceFreq::Daily),
            vol_targeting(
                15.0,
                10,
                VolTargetMode::BreadthScaled,
                TrendRebalanceFreq::Daily,
            ),
            drift_band(3.0),
        ];
        let mut reversed_strats = canonical_strats.clone();
        reversed_strats.reverse();

        let spec_a = portfolio("Canonical")
            .ticker("VT", 60.0)
            .ticker("IBIT", 40.0)
            .strategies(canonical_strats)
            .build();
        let spec_b = portfolio("Canonical")
            .ticker("VT", 60.0)
            .ticker("IBIT", 40.0)
            .strategies(reversed_strats)
            .build();

        let mut acct_a = market.init_account(&spec_a, 10_000.0);
        let mut acct_b = market.init_account(&spec_b, 10_000.0);

        for day_idx in 1..market.dates.len() {
            let (planned_a, plan_a) = market.plan_day(acct_a, day_idx);
            let (planned_b, plan_b) = market.plan_day(acct_b, day_idx);

            // Order independence: attaching strategies in reverse order yields bit-for-bit identical Account & DayTradePlan
            assert_eq!(
                planned_a, planned_b,
                "day {day_idx} account diverged by strategy order"
            );
            assert_eq!(
                plan_a, plan_b,
                "day {day_idx} trade plan diverged by strategy order"
            );

            // Idempotence: re-running strategy evaluation on the same day produces the exact same Account
            let (reapplied_a, _) = market.plan_day(planned_a.clone(), day_idx);
            assert_eq!(
                planned_a, reapplied_a,
                "day {day_idx} re-evaluation was not idempotent (feedback drift)"
            );

            let prices = market.prices_on(day_idx);
            let date = &market.dates[day_idx];
            acct_a = plan_a.execute(&planned_a, &prices, date).expect("exec a");
            acct_b = plan_b.execute(&planned_b, &prices, date).expect("exec b");
        }
    }
}
