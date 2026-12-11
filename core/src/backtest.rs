//! Portfolio allocation validation, drift-band rebalancing simulation, and
//! performance metric calculation.

use crate::benchmarks::{BENCHMARKS, all_benchmark_tickers};
use crate::error::BacktestError;
use crate::market_data::MarketData;
use crate::models::{
    AllocationInput, BacktestPoint, BacktestRequest, BacktestResponse, BenchmarkPoint,
    BenchmarkResult, BenchmarksResponse, DailyBar, DcaSummary, PerformanceMetrics, PortfolioResult,
    RebalanceEvent, RiskFreeRate, StrategyTelemetryPoint,
};
use crate::portfolio::{
    Account, DOLLAR_EPSILON, Portfolio, REPORTABLE_DOLLAR_EPSILON, Trade, ZERO_DENOMINATOR_EPSILON,
};
use crate::strategy::{MarketContext, apply_strategies_recursive};
use crate::tax;
use chrono::NaiveDate;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Named output of [`compute_metrics`], pairing summary statistics with the daily drawdown series.
#[derive(Debug, Clone)]
#[must_use]
pub struct MetricsOutput {
    pub metrics: PerformanceMetrics,
    pub drawdowns: Vec<f64>,
}

/// Yahoo Finance symbol for the 13-week U.S. Treasury bill annualized yield (%).
pub const RISK_FREE_RATE_TICKER: &str = "^IRX";

/// Fallback annualized risk-free rate (%) used only when historical `^IRX` data is unavailable.
pub const DEFAULT_FALLBACK_RF_PCT: f64 = 4.36;

/// Returns the list of tickers required to simulate all built-in benchmarks.
#[must_use]
pub fn required_benchmark_tickers() -> Vec<&'static str> {
    all_benchmark_tickers()
}

/// Resolved risk-free rate schedule passed explicitly into backtest and benchmark runs.
///
/// Callers resolve [`RiskFreeRate`] against loaded market data via [`Self::from_rate`] (or
/// construct [`Self::Constant`] / [`Self::Historical`] directly) so the simulation engine never
/// performs hidden `^IRX` lookups or inspects boolean mode flags.
#[derive(Debug, Clone, Copy)]
pub enum RiskFreeSchedule<'a> {
    Constant(f64),
    Historical {
        bars: &'a [DailyBar],
        fallback_pct: f64,
    },
}

impl<'a> RiskFreeSchedule<'a> {
    /// Resolves a declarative [`RiskFreeRate`] against optional loaded `^IRX` daily bars.
    #[must_use]
    pub fn from_rate(rate: RiskFreeRate, irx_bars: Option<&'a [DailyBar]>) -> Self {
        match rate {
            RiskFreeRate::Fixed { rate_pct } => Self::Constant(rate_pct),
            RiskFreeRate::Historical => irx_bars.filter(|bars| !bars.is_empty()).map_or(
                Self::Constant(DEFAULT_FALLBACK_RF_PCT),
                |bars| Self::Historical {
                    bars,
                    fallback_pct: DEFAULT_FALLBACK_RF_PCT,
                },
            ),
        }
    }

    /// Returns the declarative [`RiskFreeRate`] representation of this resolved schedule.
    #[must_use]
    pub const fn as_rate(&self) -> RiskFreeRate {
        match *self {
            Self::Constant(rate_pct) => RiskFreeRate::Fixed { rate_pct },
            Self::Historical { .. } => RiskFreeRate::Historical,
        }
    }

    #[must_use]
    const fn fallback_pct(&self) -> f64 {
        match *self {
            Self::Constant(rate) => rate,
            Self::Historical { fallback_pct, .. } => fallback_pct,
        }
    }

    /// Returns the annualized risk-free rate (%) prevailing on `date`, forward-filling bond holidays.
    #[must_use]
    pub fn rate_pct_for_date(&self, date: &str) -> f64 {
        match *self {
            Self::Constant(rate) => rate,
            Self::Historical { bars, fallback_pct } => {
                let idx = bars.partition_point(|b| b.date.as_str() <= date);
                let raw = if idx > 0 {
                    bars[idx - 1].adj_close
                } else if let Some(first) = bars.first() {
                    first.adj_close
                } else {
                    fallback_pct
                };
                if raw.is_finite() {
                    raw.max(0.0)
                } else {
                    fallback_pct.max(0.0)
                }
            }
        }
    }

    #[must_use]
    pub fn daily_rates_for_dates(&self, dates: &[String]) -> Vec<f64> {
        dates.iter().map(|d| self.rate_pct_for_date(d)).collect()
    }
}

pub const MAX_PORTFOLIO_ALLOCATIONS: usize = 20;
pub const MIN_INITIAL_CAPITAL: f64 = 1.0;
pub const MAX_INITIAL_CAPITAL: f64 = 1e12;
pub const MIN_REBALANCE_THRESHOLD_PCT: f64 = 0.1;
/// Maximum serialized rebalance events retained per backtest (~15 years of weekly rebalancing),
/// keeping WASM heap and JSON response sizes strictly bounded.
pub const MAX_REBALANCE_EVENTS: usize = 800;
pub const MAX_TELEMETRY_POINTS: usize = 600;
/// Standard number of stock-market trading days in a calendar year, used to convert daily
/// interest rates and daily volatility into annual numbers.
pub(crate) const TRADING_DAYS_PER_YEAR: f64 = 252.0;
/// Minimum daily dividend yield (0.001%, or 1 part in 100,000) required to count as a real payout.
///
/// Yahoo Finance's rounded daily prices occasionally wiggle by tiny fractions; ignoring anything
/// below this cutoff prevents fake micro-dividends on normal non-dividend days.
const MIN_DAILY_DIVIDEND_YIELD: f64 = 1e-5;
/// Smallest change in trend exposure (0.0001%) that counts as a real shift when compressing
/// telemetry points for the chart.
const TELEMETRY_CHANGE_EPSILON: f64 = 1e-6;
/// Relative dollar accuracy target (0.00001% of ending value) for the XIRR return solver —
/// once our guessed return matches the ending portfolio value this closely, we stop searching.
const XIRR_RELATIVE_TOLERANCE: f64 = 1e-7;
/// Smallest bracket width (0.00000001% annualized return) for the XIRR solver — once the low
/// and high guesses are this close together, we have pinned down the exact return.
const XIRR_BRACKET_EPSILON: f64 = 1e-10;

/// Derives sparse daily ex-dividend yields (`date -> fractional yield`) from Yahoo Finance's
/// split-adjusted `close` and split+dividend-adjusted `adj_close`.
///
/// Because Yahoo applies a backward factor `(1 - div / prev_close)` to prior `adj_close` bars on
/// each ex-dividend date while leaving `adj_close / close` invariant across stock splits, any
/// upward step in `m_t = adj_close_t / close_t` implies an ex-dividend yield of
/// `1 - m_prev / m_t`. Tracking a running high-water mark filters out single-bar rounding dips.
#[must_use]
pub fn extract_daily_dividend_yields<'a>(
    bars: impl IntoIterator<Item = &'a DailyBar>,
) -> HashMap<&'a str, f64> {
    let mut yields = HashMap::new();
    let mut hwm: Option<f64> = None;

    for bar in bars {
        if !bar.close.is_finite()
            || !bar.adj_close.is_finite()
            || bar.close <= 0.0
            || bar.adj_close <= 0.0
        {
            continue;
        }
        let ratio = bar.adj_close / bar.close;
        match hwm {
            None => hwm = Some(ratio),
            Some(prev) if ratio > prev => {
                let y = 1.0 - (prev / ratio);
                if y >= MIN_DAILY_DIVIDEND_YIELD {
                    yields.insert(bar.date.as_str(), y);
                }
                hwm = Some(ratio);
            }
            Some(_) => {}
        }
    }

    yields
}

/// Annualizes a daily dividend-yield series aligned with `dates` over the window's calendar span.
///
/// Day 0 is excluded because positions are entered at close on `dates[0]`; distributions accrued
/// on subsequent holding days `1..` are summed and divided by calendar years (`days / 365.25`).
#[must_use]
pub fn annualized_dividend_yield(dates: &[String], daily_div_yields: &[f64]) -> f64 {
    if dates.len() < 2 || dates.len() != daily_div_yields.len() {
        return 0.0;
    }
    let (Some(start_date), Some(end_date)) = (dates.first(), dates.last()) else {
        return 0.0;
    };
    let (Ok(d0), Ok(d_end)) = (
        NaiveDate::parse_from_str(start_date, "%Y-%m-%d"),
        NaiveDate::parse_from_str(end_date, "%Y-%m-%d"),
    ) else {
        return 0.0;
    };
    let years = ((d_end - d0).num_days().max(1) as f64) / 365.25;
    let total_yield: f64 = daily_div_yields[1..]
        .iter()
        .copied()
        .filter(|y| y.is_finite() && *y > 0.0)
        .sum();
    total_yield / years
}

fn parse_optional_date(
    raw: Option<&str>,
    field: &'static str,
) -> Result<Option<NaiveDate>, BacktestError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| BacktestError::InvalidDate {
            field,
            value: String::new(),
        })
}

/// Validates shared scalar bounds and date filters on a [`BacktestRequest`].
fn validate_request_bounds(req: &BacktestRequest) -> Result<(), BacktestError> {
    if !req.initial_capital.is_finite()
        || req.initial_capital < MIN_INITIAL_CAPITAL
        || req.initial_capital > MAX_INITIAL_CAPITAL
    {
        return Err(BacktestError::Validation(
            "Initial capital must be between $1 and $1T.".to_string(),
        ));
    }
    if let RiskFreeRate::Fixed { rate_pct } = req.risk_free_rate
        && (!rate_pct.is_finite() || !(-20.0..=50.0).contains(&rate_pct))
    {
        return Err(BacktestError::Validation(
            "Risk-free rate must be between -20% and 50%.".to_string(),
        ));
    }

    let parsed_start = parse_optional_date(req.start_date.as_deref(), "start_date")?;
    let parsed_end = parse_optional_date(req.end_date.as_deref(), "end_date")?;
    if let (Some(start), Some(end)) = (parsed_start, parsed_end)
        && start > end
    {
        return Err(BacktestError::Validation(
            "start_date must be on or before end_date.".to_string(),
        ));
    }
    Ok(())
}

/// Computes annualized return, volatility, Sharpe ratio, and daily drawdown series using a constant
/// annualized risk-free rate.
///
/// # Errors
///
/// Returns [`BacktestError::InsufficientData`] if fewer than two aligned points are supplied,
/// or [`BacktestError::InvalidDate`] if the start or end date is not `YYYY-MM-DD`.
pub fn compute_metrics(
    dates: &[String],
    values: &[f64],
    risk_free_rate_pct: f64,
) -> Result<MetricsOutput, BacktestError> {
    let rf_series = vec![risk_free_rate_pct; values.len()];
    compute_metrics_with_rf(dates, values, &rf_series)
}

/// Computes annualized return, volatility, time-varying excess-return Sharpe ratio, and daily
/// drawdown series given a per-day annualized risk-free rate (%) slice aligned with `dates`.
///
/// # Errors
///
/// Returns [`BacktestError::InsufficientData`] if fewer than two aligned points are supplied,
/// or [`BacktestError::InvalidDate`] if the start or end date is not `YYYY-MM-DD`.
pub fn compute_metrics_with_rf(
    dates: &[String],
    values: &[f64],
    daily_rf_pcts: &[f64],
) -> Result<MetricsOutput, BacktestError> {
    if dates.len() != values.len() || daily_rf_pcts.len() != values.len() || values.len() < 2 {
        return Err(BacktestError::InsufficientData(
            "At least 2 trading days are required to compute performance metrics.".to_string(),
        ));
    }

    let (Some(&start_val), Some(&end_val), Some(start_date), Some(end_date)) =
        (values.first(), values.last(), dates.first(), dates.last())
    else {
        return Err(BacktestError::InsufficientData(
            "At least 2 trading days are required to compute performance metrics.".to_string(),
        ));
    };
    let total_return = (end_val / start_val) - 1.0;

    let d0 = NaiveDate::parse_from_str(start_date, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "start_date",
            value: start_date.clone(),
        }
    })?;
    let d_end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "end_date",
            value: end_date.clone(),
        }
    })?;
    let calendar_days = (d_end - d0).num_days().max(1) as f64;
    let years = calendar_days / 365.25;

    let cagr = if start_val > 0.0 && end_val > 0.0 {
        let raw = (end_val / start_val).powf(1.0 / years) - 1.0;
        if raw.is_finite() {
            raw
        } else if total_return.is_finite() {
            total_return
        } else {
            0.0
        }
    } else {
        -1.0
    };

    // Daily total returns and daily excess returns over the prevailing risk-free rate
    let step_count = values.len() - 1;
    let mut daily_returns = Vec::with_capacity(step_count);
    let mut excess_returns = Vec::with_capacity(step_count);
    let mut best_day = f64::NEG_INFINITY;
    let mut worst_day = f64::INFINITY;
    for (idx, w) in values.windows(2).enumerate() {
        let r = if w[0] > ZERO_DENOMINATOR_EPSILON {
            (w[1] / w[0]) - 1.0
        } else {
            0.0
        };
        let rf_daily = (daily_rf_pcts[idx] / 100.0) / TRADING_DAYS_PER_YEAR;
        if r > best_day {
            best_day = r;
        }
        if r < worst_day {
            worst_day = r;
        }
        daily_returns.push(r);
        excess_returns.push(r - rf_daily);
    }

    let n = daily_returns.len() as f64;
    let mean_daily = daily_returns.iter().sum::<f64>() / n;
    let variance = if daily_returns.len() > 1 {
        daily_returns
            .iter()
            .map(|r| (r - mean_daily).powi(2))
            .sum::<f64>()
            / (n - 1.0)
    } else {
        0.0
    };
    let daily_std = variance.sqrt();
    let annualized_volatility = daily_std * TRADING_DAYS_PER_YEAR.sqrt();

    let mean_excess = excess_returns.iter().sum::<f64>() / n;
    let excess_variance = if excess_returns.len() > 1 {
        excess_returns
            .iter()
            .map(|e| (e - mean_excess).powi(2))
            .sum::<f64>()
            / (n - 1.0)
    } else {
        0.0
    };
    let excess_std = excess_variance.sqrt();
    let sharpe_ratio = if excess_std > ZERO_DENOMINATOR_EPSILON {
        (mean_excess / excess_std) * TRADING_DAYS_PER_YEAR.sqrt()
    } else {
        0.0
    };

    // Drawdowns
    let mut peak_val = start_val;
    let mut peak_date = start_date.as_str();
    let mut max_dd = 0.0;
    let mut max_dd_peak_date = start_date.as_str();
    let mut max_dd_trough_date = start_date.as_str();
    let mut drawdowns = Vec::with_capacity(values.len());

    for (date, &val) in dates.iter().zip(values.iter()) {
        if val > peak_val {
            peak_val = val;
            peak_date = date.as_str();
        }
        let dd = (val / peak_val) - 1.0;
        drawdowns.push(dd);
        if dd < max_dd {
            max_dd = dd;
            max_dd_peak_date = peak_date;
            max_dd_trough_date = date.as_str();
        }
    }

    Ok(MetricsOutput {
        metrics: PerformanceMetrics {
            cagr,
            annualized_volatility,
            dividend_yield: 0.0,
            max_drawdown: max_dd,
            max_drawdown_peak_date: max_dd_peak_date.to_string(),
            max_drawdown_trough_date: max_dd_trough_date.to_string(),
            sharpe_ratio,
            total_return,
            final_value: end_val,
            best_day,
            worst_day,
        },
        drawdowns,
    })
}

/// Computes peak-to-trough percentage drawdown series and worst drawdown metadata for a value curve.
fn compute_drawdown_series(dates: &[String], values: &[f64]) -> (Vec<f64>, f64, String, String) {
    let Some((first_date, &start_val)) = dates.first().zip(values.first()) else {
        return (Vec::new(), 0.0, String::new(), String::new());
    };
    let mut peak_val = start_val.max(0.0);
    let mut peak_date = first_date.as_str();
    let mut max_dd = 0.0;
    let mut max_dd_peak_date = first_date.as_str();
    let mut max_dd_trough_date = first_date.as_str();
    let mut drawdowns = Vec::with_capacity(values.len());

    for (date, &val) in dates.iter().zip(values.iter()) {
        if val > peak_val {
            peak_val = val;
            peak_date = date.as_str();
        }
        let dd = if peak_val > ZERO_DENOMINATOR_EPSILON {
            (val / peak_val) - 1.0
        } else {
            0.0
        };
        drawdowns.push(dd);
        if dd < max_dd {
            max_dd = dd;
            max_dd_peak_date = peak_date;
            max_dd_trough_date = date.as_str();
        }
    }

    (
        drawdowns,
        max_dd,
        max_dd_peak_date.to_string(),
        max_dd_trough_date.to_string(),
    )
}

/// Computes the annualized money-weighted internal rate of return (XIRR) for dated cashflows
/// (`flow > 0` = contribution invested, `flow < 0` = withdrawal) ending at `ending_value` on `end_date`.
///
/// Solves $\sum_i \text{flow}_i (1 + r)^{\tau_i} - V_{\text{end}} = 0$ via bracketed safeguarded
/// Newton-Raphson with bisection fallback.
#[must_use]
pub fn compute_xirr(cashflows: &[(&str, f64)], end_date: &str, ending_value: f64) -> Option<f64> {
    if cashflows.is_empty() || !ending_value.is_finite() || ending_value < 0.0 {
        return None;
    }
    let d_end = NaiveDate::parse_from_str(end_date, "%Y-%m-%d").ok()?;
    let mut terms: Vec<(f64, f64)> = Vec::with_capacity(cashflows.len());
    for &(date_str, flow) in cashflows {
        if !flow.is_finite() || flow.abs() <= DOLLAR_EPSILON {
            continue;
        }
        let d = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
        let tau = ((d_end - d).num_days().max(0) as f64) / 365.25;
        terms.push((tau, flow));
    }
    if terms.is_empty() || terms.iter().all(|&(tau, _)| tau <= 0.0) {
        return Some(0.0);
    }

    let eval = |r: f64| -> (f64, f64) {
        let base = 1.0 + r;
        let mut f = -ending_value;
        let mut df = 0.0;
        for &(tau, flow) in &terms {
            let pow = base.powf(tau);
            f += flow * pow;
            if tau > 0.0 {
                df += flow * tau * base.powf(tau - 1.0);
            }
        }
        (f, df)
    };

    const GRID: &[f64] = &[
        -0.999, -0.95, -0.8, -0.5, -0.25, -0.1, 0.0, 0.05, 0.1, 0.2, 0.35, 0.5, 1.0, 2.0, 5.0,
        10.0, 50.0,
    ];

    let mut bracket: Option<(f64, f64, f64, f64)> = None;
    let mut prev_r = GRID[0];
    let (mut prev_f, _) = eval(prev_r);
    if prev_f.abs() <= DOLLAR_EPSILON {
        return Some(prev_r);
    }
    for &r in &GRID[1..] {
        let (f, _) = eval(r);
        if f.abs() <= DOLLAR_EPSILON {
            return Some(r);
        }
        if prev_f.is_finite() && f.is_finite() && prev_f.signum() != f.signum() {
            bracket = Some((prev_r, r, prev_f, f));
            break;
        }
        prev_r = r;
        prev_f = f;
    }

    let (mut lo, mut hi, mut f_lo, _f_hi) = bracket?;
    let mut r = 0.5 * (lo + hi);
    let tol = XIRR_RELATIVE_TOLERANCE * ending_value.max(1.0);

    for _ in 0..80 {
        let (f, df) = eval(r);
        if !f.is_finite() {
            r = 0.5 * (lo + hi);
            continue;
        }
        if f.abs() <= tol || (hi - lo) <= XIRR_BRACKET_EPSILON {
            return Some(r);
        }
        if f.signum() == f_lo.signum() {
            lo = r;
            f_lo = f;
        } else {
            hi = r;
        }

        let newton = if df.is_finite() && df.abs() > ZERO_DENOMINATOR_EPSILON {
            let cand = r - f / df;
            if cand > lo && cand < hi {
                Some(cand)
            } else {
                None
            }
        } else {
            None
        };
        r = newton.unwrap_or(0.5 * (lo + hi));
    }

    Some(r)
}

/// Computes the XIRR-adjusted money-weighted Sharpe ratio anchored to the cashflow-free
/// time-weighted Sharpe (`twr_sharpe + (xirr - twr_cagr) / twr_vol`).
///
/// Reduces identically to `twr_sharpe` when `xirr == twr_cagr`, and moves monotonically in
/// lockstep with timing alpha (`xirr - twr_cagr`) without penalizing late-window compounding.
#[must_use]
fn compute_xirr_adjusted_sharpe(twr: &PerformanceMetrics, xirr: f64) -> f64 {
    if twr.annualized_volatility > ZERO_DENOMINATOR_EPSILON
        && xirr.is_finite()
        && twr.cagr.is_finite()
    {
        twr.sharpe_ratio + (xirr - twr.cagr) / twr.annualized_volatility
    } else {
        twr.sharpe_ratio
    }
}

/// Validates a [`BacktestRequest`] (scalar bounds, dates, nested portfolio tree, and strategies).
///
/// # Errors
///
/// Returns [`BacktestError`] if bounds, dates, nested portfolios, or strategies are invalid.
pub fn validate_portfolio_request(req: &BacktestRequest) -> Result<Portfolio, BacktestError> {
    validate_request_bounds(req)?;
    req.portfolio.validate()
}

fn collect_strategy_names(spec: &Portfolio, out: &mut Vec<String>) {
    for s in &spec.strategies {
        let name = s.name().to_string();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    for slice in &spec.slices {
        if let crate::portfolio::AllocationTarget::Portfolio { portfolio } = &slice.target {
            collect_strategy_names(portfolio, out);
        }
    }
}

/// Runs a full recursive portfolio backtest with stateless strategies and dual DCA/TWR benchmark series.
///
/// # Errors
///
/// Returns [`BacktestError`] if required historical bars are missing or validation fails.
pub fn run_portfolio_backtest(
    req: &BacktestRequest,
    spec: Portfolio,
    rf_schedule: RiskFreeSchedule<'_>,
    market_data: &MarketData,
) -> Result<BacktestResponse, BacktestError> {
    let bars_by_ticker = &market_data.bars_by_ticker;
    let coverage_by_ticker = &market_data.coverage_by_ticker;
    let leaf_tickers = spec.leaf_tickers();
    if leaf_tickers.is_empty() {
        return Err(BacktestError::Validation(
            "Portfolio must reference at least one ticker.".to_string(),
        ));
    }

    let mut limiting_ticker = String::new();
    let mut youngest_start = String::new();
    let mut earliest_end: Option<String> = None;

    let mut price_maps: HashMap<&str, HashMap<&str, f64>> =
        HashMap::with_capacity(leaf_tickers.len());
    let mut portfolio_date_sets: Vec<HashSet<&str>> = Vec::with_capacity(leaf_tickers.len());
    let mut ticker_first_dates: Vec<&str> = Vec::with_capacity(leaf_tickers.len());

    for ticker in &leaf_tickers {
        let bars = bars_by_ticker.get(ticker).ok_or_else(|| {
            BacktestError::InsufficientData(format!("No price data loaded for '{ticker}'"))
        })?;
        let (Some(first_bar), Some(last_bar)) = (bars.first(), bars.last()) else {
            return Err(BacktestError::InsufficientData(format!(
                "Insufficient historical data for '{ticker}' (only {} daily bars).",
                bars.len()
            )));
        };
        if bars.len() < 2 {
            return Err(BacktestError::InsufficientData(format!(
                "Insufficient historical data for '{ticker}' (only {} daily bars).",
                bars.len()
            )));
        }

        let first = first_bar.date.as_str();
        let last = last_bar.date.as_str();
        if youngest_start.is_empty() || first > youngest_start.as_str() {
            youngest_start = first.to_string();
            limiting_ticker.clone_from(ticker);
        }
        match &earliest_end {
            None => earliest_end = Some(last.to_string()),
            Some(cur) if last < cur.as_str() => earliest_end = Some(last.to_string()),
            _ => {}
        }

        let mut map = HashMap::with_capacity(bars.len());
        let mut date_set = HashSet::with_capacity(bars.len());
        for bar in bars {
            let d = bar.date.as_str();
            map.insert(d, bar.adj_close);
            date_set.insert(d);
        }
        price_maps.insert(ticker.as_str(), map);
        portfolio_date_sets.push(date_set);
        ticker_first_dates.push(first);
    }

    let mut effective_start = youngest_start;
    if req.align_to_benchmarks && req.include_benchmarks {
        for bench in BENCHMARKS {
            if let Some(first) = bars_by_ticker.get(bench.ticker).and_then(|b| b.first())
                && first.date > effective_start
            {
                effective_start.clone_from(&first.date);
                limiting_ticker = bench.ticker.to_string();
            }
        }
    }

    if let Some(ref user_start) = req.start_date {
        let trimmed = user_start.trim();
        if !trimmed.is_empty() {
            let parsed = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|_| {
                BacktestError::InvalidDate {
                    field: "start_date",
                    value: String::new(),
                }
            })?;
            let normalized = parsed.format("%Y-%m-%d").to_string();
            if normalized.as_str() > effective_start.as_str() {
                effective_start = normalized;
            }
        }
    }

    let mut effective_end = earliest_end.unwrap_or_default();
    if let Some(ref user_end) = req.end_date {
        let trimmed = user_end.trim();
        if !trimmed.is_empty() {
            let parsed = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|_| {
                BacktestError::InvalidDate {
                    field: "end_date",
                    value: String::new(),
                }
            })?;
            let normalized = parsed.format("%Y-%m-%d").to_string();
            if normalized.as_str() < effective_end.as_str() {
                effective_end = normalized;
            }
        }
    }

    let mut common_dates: Vec<String> = portfolio_date_sets[0]
        .iter()
        .copied()
        .filter(|&d| {
            d >= effective_start.as_str()
                && d <= effective_end.as_str()
                && portfolio_date_sets[1..].iter().all(|set| set.contains(d))
        })
        .map(str::to_string)
        .collect();
    common_dates.sort();

    let (Some(actual_start), Some(actual_end)) =
        (common_dates.first().cloned(), common_dates.last().cloned())
    else {
        return Err(BacktestError::InsufficientData(format!(
            "Not enough overlapping trading days between {effective_start} and {effective_end} across the selected portfolio tickers."
        )));
    };
    if common_dates.len() < 2 {
        return Err(BacktestError::InsufficientData(format!(
            "Not enough overlapping trading days between {effective_start} and {effective_end} across the selected portfolio tickers."
        )));
    }

    let d0 = NaiveDate::parse_from_str(&actual_start, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "cached start_date",
            value: actual_start.clone(),
        }
    })?;
    let d1 = NaiveDate::parse_from_str(&actual_end, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "cached end_date",
            value: actual_end.clone(),
        }
    })?;
    let years = ((d1 - d0).num_days().max(1) as f64) / 365.25;

    // Preserve pre-start trading dates (up to MAX_LOOKBACK_DAYS + 5) so strategies like Trend
    // Following, Risk Parity, and Volatility Targeting can warm up from real historical prices
    // even when a date filter or younger sibling ticker starts the simulation window later.
    let mut pre_candidates = std::collections::BTreeSet::new();
    for set in &portfolio_date_sets {
        for &d in set {
            if d < actual_start.as_str() {
                pre_candidates.insert(d);
            }
        }
    }
    let mut pre_dates: Vec<String> = pre_candidates
        .into_iter()
        .filter(|&d| {
            let mut active_count = 0usize;
            for (&first_d, set) in ticker_first_dates.iter().zip(portfolio_date_sets.iter()) {
                if first_d <= d {
                    active_count += 1;
                    if !set.contains(d) {
                        return false;
                    }
                }
            }
            active_count > 0
        })
        .map(str::to_string)
        .collect();
    let max_pre = crate::strategy::MAX_LOOKBACK_DAYS + 5;
    if pre_dates.len() > max_pre {
        pre_dates.drain(0..(pre_dates.len() - max_pre));
    }

    let sim_start_idx = pre_dates.len();
    let mut all_dates = Vec::with_capacity(sim_start_idx + common_dates.len());
    all_dates.extend(pre_dates);
    all_dates.extend(common_dates.iter().cloned());

    let common_date_set: HashSet<&str> = common_dates.iter().map(String::as_str).collect();
    let ticker_div_yields: HashMap<&str, HashMap<&str, f64>> = leaf_tickers
        .iter()
        .filter_map(|ticker| {
            let bars = bars_by_ticker.get(ticker.as_str())?;
            let yields = extract_daily_dividend_yields(
                bars.iter()
                    .filter(|b| common_date_set.contains(b.date.as_str())),
            );
            Some((ticker.as_str(), yields))
        })
        .collect();

    // Build dense aligned price vectors per leaf ticker so MarketContext borrows slices with zero copies:
    // - `dense_prices`: total-return (`adj_close`) series for Trend, Risk Parity, and Vol Targeting signals.
    // - `dense_val_prices`: split-adjusted ex-dividend series (`adj_close * cumprod(1 - y_t)`) matching
    //   real share units so dividends can be paid as exact cash and routed (water-fill default or DRIP)
    //   with exact FIFO/HIFO cost-basis lots.
    let mut dense_prices: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut dense_val_prices: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for ticker in &leaf_tickers {
        let mut vec = Vec::with_capacity(all_dates.len());
        let mut val_vec = Vec::with_capacity(all_dates.len());
        let map = price_maps.get(ticker.as_str()).ok_or_else(|| {
            BacktestError::InsufficientData(format!("No price data loaded for '{ticker}'"))
        })?;
        let div_map = ticker_div_yields.get(ticker.as_str());
        let mut ex_div_factor = 1.0;
        for (idx, date) in all_dates.iter().enumerate() {
            if idx < sim_start_idx {
                vec.push(map.get(date.as_str()).copied().unwrap_or(f64::NAN));
                val_vec.push(f64::NAN);
            } else {
                let p =
                    map.get(date.as_str())
                        .copied()
                        .ok_or_else(|| BacktestError::MissingPrice {
                            ticker: ticker.clone(),
                            date: date.clone(),
                        })?;
                if idx > sim_start_idx
                    && let Some(&y) = div_map.and_then(|m| m.get(date.as_str()))
                    && y > 0.0
                    && y < 1.0
                {
                    ex_div_factor *= 1.0 - y;
                }
                vec.push(p);
                val_vec.push(p * ex_div_factor);
            }
        }
        dense_prices.insert(ticker.clone(), vec);
        dense_val_prices.insert(ticker.clone(), val_vec);
    }

    let price_slices: BTreeMap<String, &[f64]> = dense_prices
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let val_price_slices: BTreeMap<String, &[f64]> = dense_val_prices
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();

    let day_prices_at = |idx: usize| -> BTreeMap<String, f64> {
        dense_val_prices
            .iter()
            .map(|(k, v)| (k.clone(), v[idx]))
            .collect()
    };

    let p0 = day_prices_at(sim_start_idx);
    let mut portfolio = Account::from_portfolio(&spec, req.initial_capital, &p0, &common_dates[0])?;
    let initial_leaf_shares = portfolio.leaf_shares();
    let start_naive = NaiveDate::parse_from_str(&common_dates[0], "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "start_date",
            value: common_dates[0].clone(),
        }
    })?;
    let mut daily_trades: Vec<(String, NaiveDate, Vec<Trade>)> = Vec::new();
    let mut tax_tracker = spec
        .tax_drag_config()
        .map(|cfg| tax::AnnualTaxTracker::new(cfg, start_naive, &initial_leaf_shares, &p0));

    let daily_rf_pcts = rf_schedule.daily_rates_for_dates(&common_dates);
    let effective_rf_pct = if daily_rf_pcts.is_empty() {
        rf_schedule.fallback_pct()
    } else {
        daily_rf_pcts.iter().sum::<f64>() / (daily_rf_pcts.len() as f64)
    };

    let mut dollar_values: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut twr_values: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut portfolio_div_yields: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut net_invested_series: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut cash_flow_by_date: HashMap<String, f64> = HashMap::new();

    let mut total_contributed = 0.0;
    let mut total_withdrawn = 0.0;
    let mut running_net_invested = req.initial_capital;
    let mut dated_cashflows: Vec<(&str, f64)> =
        vec![(common_dates[0].as_str(), req.initial_capital)];

    let mut rebalance_count = 0usize;
    let mut rebalance_events: VecDeque<RebalanceEvent> = VecDeque::new();
    let mut rebalanced_dates = HashSet::new();
    let mut liquidated = false;
    let collect_telemetry = spec.has_telemetry_strategy();
    let collect_ticker_trend = spec.has_trend_strategy();
    let mut raw_telemetry: Vec<StrategyTelemetryPoint> = if collect_telemetry {
        Vec::with_capacity(common_dates.len().min(MAX_TELEMETRY_POINTS * 2))
    } else {
        Vec::new()
    };

    for (day_idx, date) in common_dates.iter().enumerate() {
        let full_idx = sim_start_idx + day_idx;
        let day_prices = day_prices_at(full_idx);

        if liquidated {
            portfolio_div_yields.push(0.0);
            dollar_values.push(0.0);
            net_invested_series.push(running_net_invested);
            twr_values.push(0.0);
            if collect_telemetry {
                raw_telemetry.push(StrategyTelemetryPoint {
                    date: date.clone(),
                    gross_exposure_pct: 0.0,
                    trend_exposure: 0.0,
                    ticker_trend_exposure: BTreeMap::new(),
                    weights: BTreeMap::new(),
                });
                if raw_telemetry.len() >= MAX_TELEMETRY_POINTS * 2 {
                    raw_telemetry = compact_strategy_telemetry(raw_telemetry, MAX_TELEMETRY_POINTS);
                }
            }
            continue;
        }

        let port_div_yield = if day_idx > 0
            && ticker_div_yields
                .values()
                .any(|m| m.contains_key(date.as_str()))
        {
            let prev_prices = day_prices_at(full_idx - 1);
            let prev_date = &common_dates[day_idx - 1];
            let prev_equity = portfolio.total_value(&prev_prices, prev_date)?;
            if prev_equity > DOLLAR_EPSILON {
                portfolio
                    .leaf_shares()
                    .iter()
                    .filter_map(|(ticker, &shares)| {
                        let div_y = ticker_div_yields.get(ticker.as_str())?.get(date.as_str())?;
                        let prev_p = prev_prices.get(ticker)?;
                        Some(((shares * prev_p) / prev_equity) * div_y)
                    })
                    .sum::<f64>()
                    .max(0.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        portfolio_div_yields.push(port_div_yield);

        if day_idx > 0 {
            let overnight_rf_pct = daily_rf_pcts[day_idx - 1];
            let daily_rf = (overnight_rf_pct / 100.0) / TRADING_DAYS_PER_YEAR;
            portfolio = portfolio.accrue_cash(daily_rf);

            // Margin wipeout: if leveraged net equity hits <= $0, liquidate all positions to $0
            // cash (0 shares, $0 debt) and stay at $0 for all remaining days.
            if portfolio.total_cash() < -DOLLAR_EPSILON
                && portfolio.total_value(&day_prices, date)? <= DOLLAR_EPSILON
            {
                liquidated = true;
                let before_liq = portfolio.clone();
                portfolio = portfolio.liquidate_to_zero();
                let trades = Account::diff_trades(&before_liq, &portfolio, &day_prices, date)?;
                if !trades.is_empty() {
                    rebalance_count += 1;
                    rebalanced_dates.insert(date.clone());
                    let step_date = NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| {
                        BacktestError::InvalidDate {
                            field: "date",
                            value: date.clone(),
                        }
                    })?;
                    if rebalance_events.len() == MAX_REBALANCE_EVENTS {
                        rebalance_events.pop_front();
                    }
                    rebalance_events.push_back(RebalanceEvent {
                        date: date.clone(),
                        portfolio_value: 0.0,
                        triggers: vec![crate::portfolio::RebalanceTrigger::Signal {
                            strategy: "Margin Liquidation".to_string(),
                        }],
                        weights_before: BTreeMap::new(),
                        weights_after: BTreeMap::new(),
                        trades: trades.clone(),
                        realized_gains: None,
                    });
                    if let Some(tracker) = tax_tracker.as_mut() {
                        tracker.record_trades(step_date, &trades);
                    }
                    daily_trades.push((date.clone(), step_date, trades));
                }
                dollar_values.push(0.0);
                net_invested_series.push(running_net_invested);
                twr_values.push(0.0);
                if collect_telemetry {
                    raw_telemetry.push(StrategyTelemetryPoint {
                        date: date.clone(),
                        gross_exposure_pct: 0.0,
                        trend_exposure: 0.0,
                        ticker_trend_exposure: BTreeMap::new(),
                        weights: BTreeMap::new(),
                    });
                    if raw_telemetry.len() >= MAX_TELEMETRY_POINTS * 2 {
                        raw_telemetry =
                            compact_strategy_telemetry(raw_telemetry, MAX_TELEMETRY_POINTS);
                    }
                }
                continue;
            }

            let day_div_yields: BTreeMap<String, f64> = ticker_div_yields
                .iter()
                .filter_map(|(&ticker, yields)| {
                    let &y = yields.get(date.as_str())?;
                    (y > 0.0 && y < 1.0).then(|| (ticker.to_string(), y))
                })
                .collect();
            let step_date = if !day_div_yields.is_empty() || tax_tracker.is_some() {
                Some(NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| {
                    BacktestError::InvalidDate {
                        field: "date",
                        value: date.clone(),
                    }
                })?)
            } else {
                None
            };

            if !day_div_yields.is_empty() {
                let before_div = portfolio.clone();
                let (next_portfolio, gross_dividends) =
                    portfolio.apply_dividends_with_total(&day_prices, &day_div_yields, date)?;
                portfolio = next_portfolio;
                let div_trades = Account::diff_trades(&before_div, &portfolio, &day_prices, date)?;
                if let Some(sd) = step_date {
                    if let Some(tracker) = tax_tracker.as_mut() {
                        tracker.record_dividends(sd, gross_dividends);
                        tracker.record_trades(sd, &div_trades);
                    }
                    if !div_trades.is_empty() {
                        daily_trades.push((date.clone(), sd, div_trades));
                    }
                }
            }

            // Annual Tax Drag settlement: on the first trading day on or after April 15, deduct
            // prior calendar year capital gains + dividend taxes directly from portfolio equity.
            if let (Some(tracker), Some(sd)) = (tax_tracker.as_mut(), step_date)
                && let Some(bill) = tracker.settle_due_tax(sd)
            {
                let before_tax = portfolio.clone();
                let before_val = before_tax.total_value(&day_prices, date)?;
                if before_val > DOLLAR_EPSILON {
                    let weights_before = before_tax.leaf_weights_pct(&day_prices, date)?;
                    portfolio = portfolio.pay_tax(bill.total_tax, &day_prices, date)?;
                    let after_val = portfolio.total_value(&day_prices, date)?;
                    let actual_paid = (before_val - after_val).max(0.0);
                    if actual_paid > REPORTABLE_DOLLAR_EPSILON {
                        tracker.record_paid(&bill, actual_paid);
                        let tax_trades =
                            Account::diff_trades(&before_tax, &portfolio, &day_prices, date)?;
                        tracker.record_trades(sd, &tax_trades);
                        let weights_after = portfolio.leaf_weights_pct(&day_prices, date)?;
                        rebalance_count += 1;
                        rebalanced_dates.insert(date.clone());
                        if rebalance_events.len() == MAX_REBALANCE_EVENTS {
                            rebalance_events.pop_front();
                        }
                        rebalance_events.push_back(RebalanceEvent {
                            date: date.clone(),
                            portfolio_value: after_val,
                            triggers: vec![crate::portfolio::RebalanceTrigger::Signal {
                                strategy: tracker.strategy_name().to_string(),
                            }],
                            weights_before,
                            weights_after,
                            trades: tax_trades.clone(),
                            realized_gains: None,
                        });
                        if !tax_trades.is_empty() {
                            daily_trades.push((date.clone(), sd, tax_trades));
                        }
                    }
                }
            }
        }

        let ctx = MarketContext {
            day_index: full_idx,
            sim_start_index: sim_start_idx,
            dates: &all_dates,
            prices_by_ticker: &price_slices,
            valuation_prices_by_ticker: &val_price_slices,
            risk_free_rate_pct: daily_rf_pcts[day_idx],
        };
        let (account, plan) = apply_strategies_recursive(portfolio, &ctx);

        let cash_flow = plan.cash_flow();
        if cash_flow > 0.0 {
            total_contributed += cash_flow;
            running_net_invested += cash_flow;
            cash_flow_by_date.insert(date.clone(), cash_flow);
            dated_cashflows.push((date.as_str(), cash_flow));
        } else if cash_flow < 0.0 {
            total_withdrawn += -cash_flow;
            running_net_invested += cash_flow;
            cash_flow_by_date.insert(date.clone(), cash_flow);
            dated_cashflows.push((date.as_str(), cash_flow));
        }

        let current_val = account.total_value(&day_prices, date)?;
        dollar_values.push(current_val);
        net_invested_series.push(running_net_invested);

        let twr_val = if day_idx == 0 {
            req.initial_capital
        } else {
            let prev_dollar = dollar_values[day_idx - 1];
            let prev_twr = twr_values[day_idx - 1];
            if prev_dollar > DOLLAR_EPSILON {
                let pre_flow_val = (current_val - cash_flow).max(0.0);
                let daily_ret = (pre_flow_val / prev_dollar) - 1.0;
                (prev_twr * (1.0 + daily_ret)).max(0.0)
            } else {
                prev_twr
            }
        };
        twr_values.push(twr_val);

        portfolio = if day_idx > 0 || plan.needs_rebalance() {
            let triggers = if current_val > DOLLAR_EPSILON {
                plan.rebalance_triggers()
            } else {
                Vec::new()
            };
            let next_account = plan.execute(&account, &day_prices, date)?;
            let trades = Account::diff_trades(&account, &next_account, &day_prices, date)?;
            if !triggers.is_empty() && !trades.is_empty() {
                rebalance_count += 1;
                rebalanced_dates.insert(date.clone());
                let before = account.leaf_weights_pct(&day_prices, date)?;
                let after = next_account.leaf_weights_pct(&day_prices, date)?;
                if rebalance_events.len() == MAX_REBALANCE_EVENTS {
                    rebalance_events.pop_front();
                }
                rebalance_events.push_back(RebalanceEvent {
                    date: date.clone(),
                    portfolio_value: current_val,
                    triggers,
                    weights_before: before,
                    weights_after: after,
                    trades: trades.clone(),
                    realized_gains: None,
                });
            }
            if !trades.is_empty() {
                let step_date = NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| {
                    BacktestError::InvalidDate {
                        field: "date",
                        value: date.clone(),
                    }
                })?;
                if let Some(tracker) = tax_tracker.as_mut() {
                    tracker.record_trades(step_date, &trades);
                }
                daily_trades.push((date.clone(), step_date, trades));
            }
            next_account
        } else {
            account
        };

        if collect_telemetry {
            let gross_exposure_pct = portfolio.gross_exposure_pct(&day_prices, date)?;
            let (trend_exposure, ticker_trend_exposure) = if collect_ticker_trend {
                portfolio.trend_exposure_summary()
            } else {
                (1.0, BTreeMap::new())
            };
            let weights = portfolio
                .leaf_weights_pct(&day_prices, date)?
                .into_iter()
                .map(|(k, v)| (k, (v * 10.0).round() / 10.0))
                .collect();
            raw_telemetry.push(StrategyTelemetryPoint {
                date: date.clone(),
                gross_exposure_pct: (gross_exposure_pct * 10.0).round() / 10.0,
                trend_exposure,
                ticker_trend_exposure,
                weights,
            });
            // Keep WASM heap strictly bounded during multi-decade daily simulations.
            if raw_telemetry.len() >= MAX_TELEMETRY_POINTS * 2 {
                raw_telemetry = compact_strategy_telemetry(raw_telemetry, MAX_TELEMETRY_POINTS);
            }
        }
    }

    let strategy_telemetry = if collect_telemetry {
        compact_strategy_telemetry(raw_telemetry, MAX_TELEMETRY_POINTS)
    } else {
        Vec::new()
    };

    // Pure post-pass tax realization over the chronological trade log (decoupled from simulation).
    let tax_report = tax::realize_tax_lots(start_naive, &initial_leaf_shares, &p0, &daily_trades);
    let realized_gains =
        tax::compact_realized_gains(tax_report.daily_realized_gains, MAX_REBALANCE_EVENTS);
    let rebalance_events: Vec<RebalanceEvent> = rebalance_events
        .into_iter()
        .map(|ev| {
            let realized = tax_report.by_date.get(&ev.date).copied();
            RebalanceEvent {
                realized_gains: realized,
                ..ev
            }
        })
        .collect();

    let MetricsOutput {
        metrics: mut port_metrics,
        drawdowns: port_dds,
    } = compute_metrics_with_rf(&common_dates, &twr_values, &daily_rf_pcts)?;
    port_metrics.dividend_yield = annualized_dividend_yield(&common_dates, &portfolio_div_yields);

    // Data-driven: emit money-weighted metrics and dual curves whenever external cash flows
    // actually occurred (regardless of which CashFlow strategy produced them).
    let has_external_cash_flows = total_contributed > 0.0 || total_withdrawn > 0.0;

    let (port_dca_dds, dca_money_weighted_metrics) = if has_external_cash_flows {
        let (dca_dds, dca_max_dd, dca_dd_peak, dca_dd_trough) =
            compute_drawdown_series(&common_dates, &dollar_values);
        let ending_value = dollar_values.last().copied().unwrap_or(req.initial_capital);
        let dollar_gain = ending_value - running_net_invested;
        let xirr =
            compute_xirr(&dated_cashflows, &actual_end, ending_value).unwrap_or(port_metrics.cagr);
        let total_invested = req.initial_capital + total_contributed;
        let total_return = if running_net_invested > REPORTABLE_DOLLAR_EPSILON {
            dollar_gain / running_net_invested
        } else if total_invested > REPORTABLE_DOLLAR_EPSILON {
            dollar_gain / total_invested
        } else {
            0.0
        };
        let mw_sharpe = compute_xirr_adjusted_sharpe(&port_metrics, xirr);
        let mw_metrics = PerformanceMetrics {
            cagr: xirr,
            annualized_volatility: port_metrics.annualized_volatility,
            dividend_yield: port_metrics.dividend_yield,
            max_drawdown: dca_max_dd,
            max_drawdown_peak_date: dca_dd_peak,
            max_drawdown_trough_date: dca_dd_trough,
            sharpe_ratio: mw_sharpe,
            total_return,
            final_value: ending_value,
            best_day: port_metrics.best_day,
            worst_day: port_metrics.worst_day,
        };
        (Some(dca_dds), Some(mw_metrics))
    } else {
        (None, None)
    };

    // Simulate standard ETF benchmarks (only when requested; secondary custom backtest calls
    // pass `include_benchmarks: false` so the Worker skips loading & serializing 8,500+ benchmark rows).
    let emit_full_benchmark_history = req.include_benchmarks
        && !req.align_to_benchmarks
        && req
            .start_date
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        && req.end_date.as_deref().is_none_or(|s| s.trim().is_empty());

    let mut benchmarks = Vec::with_capacity(if req.include_benchmarks {
        BENCHMARKS.len()
    } else {
        0
    });
    let mut bench_value_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_dd_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_div_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_dca_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut benchmark_ending_values: BTreeMap<String, f64> = BTreeMap::new();
    let mut all_series_dates: std::collections::BTreeSet<&str> =
        common_dates.iter().map(String::as_str).collect();

    if req.include_benchmarks {
        for bench in BENCHMARKS {
            let ticker = bench.ticker;
            if let Some(bars) = bars_by_ticker.get(ticker) {
                let bench_bars: Vec<&DailyBar> = if emit_full_benchmark_history {
                    bars.iter().collect()
                } else {
                    bars.iter()
                        .filter(|b| {
                            b.date.as_str() >= actual_start.as_str()
                                && b.date.as_str() <= actual_end.as_str()
                        })
                        .collect()
                };

                if bench_bars.len() >= 2 {
                    let b_dates: Vec<String> = bench_bars.iter().map(|b| b.date.clone()).collect();
                    if emit_full_benchmark_history {
                        for b in &bench_bars {
                            all_series_dates.insert(b.date.as_str());
                        }
                    }
                    let base_price = bench_bars[0].adj_close;
                    let b_values: Vec<f64> = bench_bars
                        .iter()
                        .map(|b| req.initial_capital * (b.adj_close / base_price))
                        .collect();

                    let b_rf_pcts = rf_schedule.daily_rates_for_dates(&b_dates);
                    let MetricsOutput {
                        metrics: mut b_metrics,
                        drawdowns: b_dds,
                    } = compute_metrics_with_rf(&b_dates, &b_values, &b_rf_pcts)?;
                    let b_div_map = extract_daily_dividend_yields(bench_bars.iter().copied());
                    let b_daily_divs: Vec<f64> = b_dates
                        .iter()
                        .map(|d| b_div_map.get(d.as_str()).copied().unwrap_or(0.0))
                        .collect();
                    b_metrics.dividend_yield = annualized_dividend_yield(&b_dates, &b_daily_divs);

                    let mut v_map = HashMap::with_capacity(bench_bars.len());
                    let mut dd_map = HashMap::with_capacity(bench_bars.len());
                    for ((b, &v), &dd) in bench_bars.iter().zip(b_values.iter()).zip(b_dds.iter()) {
                        v_map.insert(b.date.as_str(), v);
                        dd_map.insert(b.date.as_str(), dd);
                    }
                    bench_value_lookup.insert(ticker, v_map);
                    bench_dd_lookup.insert(ticker, dd_map);
                    bench_div_lookup.insert(ticker, b_div_map);

                    if has_external_cash_flows {
                        let dca_window_bars: Vec<&DailyBar> = bench_bars
                            .iter()
                            .copied()
                            .filter(|b| {
                                b.date.as_str() >= actual_start.as_str()
                                    && b.date.as_str() <= actual_end.as_str()
                            })
                            .collect();
                        if let Some(first_dca_bar) = dca_window_bars.first() {
                            let mut dca_map = HashMap::with_capacity(dca_window_bars.len());
                            let mut b_shares = req.initial_capital / first_dca_bar.adj_close;
                            let mut last_dca_val = req.initial_capital;
                            for bar in &dca_window_bars {
                                let cur_val = b_shares * bar.adj_close;
                                let cf = cash_flow_by_date.get(&bar.date).copied().unwrap_or(0.0);
                                let after_cf = (cur_val + cf).max(0.0);
                                b_shares = after_cf / bar.adj_close;
                                last_dca_val = after_cf;
                                dca_map.insert(bar.date.as_str(), after_cf);
                            }
                            bench_dca_lookup.insert(ticker, dca_map);
                            benchmark_ending_values.insert(ticker.to_string(), last_dca_val);
                        }
                    }

                    if let (Some(b_start), Some(b_end)) = (b_dates.first(), b_dates.last()) {
                        let same_window = b_start == &actual_start && b_end == &actual_end;
                        benchmarks.push(BenchmarkResult {
                            ticker: ticker.to_string(),
                            label: bench.label.to_string(),
                            description: bench.description.to_string(),
                            start_date: b_start.clone(),
                            end_date: b_end.clone(),
                            same_window,
                            expense_ratio_pct: crate::fees::known_etf_expense_ratio(ticker),
                            metrics: b_metrics,
                            allocations: vec![AllocationInput {
                                ticker: ticker.to_string(),
                                weight: 100.0,
                            }],
                        });
                    }
                }
            }
        }
    }

    let series: Vec<BacktestPoint> = common_dates
        .iter()
        .enumerate()
        .map(|(i, date)| BacktestPoint {
            date: date.clone(),
            value: twr_values[i],
            dd: port_dds[i],
            rebalanced: rebalanced_dates.contains(date),
            rf_pct: Some(daily_rf_pcts[i]),
            div_yield: {
                let y = portfolio_div_yields[i];
                (y >= MIN_DAILY_DIVIDEND_YIELD).then_some(y)
            },
            dca_value: has_external_cash_flows.then_some(dollar_values[i]),
            dca_dd: port_dca_dds.as_ref().map(|dds| dds[i]),
            net_invested: has_external_cash_flows.then_some(net_invested_series[i]),
        })
        .collect();

    let benchmark_series: Vec<BenchmarkPoint> = if req.include_benchmarks {
        let series_dates: Vec<String> = all_series_dates.into_iter().map(str::to_string).collect();
        let series_rf_pcts = rf_schedule.daily_rates_for_dates(&series_dates);
        series_dates
            .iter()
            .enumerate()
            .map(|(idx, date)| {
                let date_str = date.as_str();
                let mut bench_vals = BTreeMap::new();
                let mut bench_dds = BTreeMap::new();
                let mut bench_divs = BTreeMap::new();
                let mut bench_dca_vals = BTreeMap::new();
                for b in &benchmarks {
                    let b_ticker = b.ticker.as_str();
                    if let Some(&v) = bench_value_lookup
                        .get(b_ticker)
                        .and_then(|m| m.get(date_str))
                    {
                        bench_vals.insert(b.ticker.clone(), v);
                    }
                    if let Some(&d) = bench_dd_lookup.get(b_ticker).and_then(|m| m.get(date_str)) {
                        bench_dds.insert(b.ticker.clone(), d);
                    }
                    if let Some(&dy) = bench_div_lookup.get(b_ticker).and_then(|m| m.get(date_str))
                    {
                        bench_divs.insert(b.ticker.clone(), dy);
                    }
                    if has_external_cash_flows
                        && let Some(&dv) =
                            bench_dca_lookup.get(b_ticker).and_then(|m| m.get(date_str))
                    {
                        bench_dca_vals.insert(b.ticker.clone(), dv);
                    }
                }
                BenchmarkPoint {
                    date: date.clone(),
                    benchmarks: bench_vals,
                    benchmark_dds: bench_dds,
                    benchmarks_dca: bench_dca_vals,
                    rf_pct: Some(series_rf_pcts[idx]),
                    benchmark_divs: bench_divs,
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let effective_allocs = spec.effective_leaf_allocations();
    let mut ticker_coverage = Vec::new();
    let mut seen_cov = HashSet::new();
    for ticker in &leaf_tickers {
        if seen_cov.insert(ticker.as_str())
            && let Some(cov) = coverage_by_ticker.get(ticker)
        {
            ticker_coverage.push(cov.clone());
        }
    }

    let portfolio_expense_ratio =
        crate::fees::aggregate_weighted_expense_ratio(effective_allocs.iter().map(|a| {
            (
                a.ticker.as_str(),
                a.weight,
                coverage_by_ticker
                    .get(&a.ticker)
                    .and_then(|c| c.name.as_deref()),
            )
        }));

    let mut strategy_names = Vec::new();
    collect_strategy_names(&spec, &mut strategy_names);

    let dca_summary = if has_external_cash_flows {
        let ending_value = dollar_values.last().copied().unwrap_or(req.initial_capital);
        Some(DcaSummary {
            total_contributed,
            total_withdrawn,
            net_invested: running_net_invested,
            ending_value,
            dollar_gain: ending_value - running_net_invested,
            benchmark_ending_values,
            money_weighted_metrics: dca_money_weighted_metrics,
        })
    } else {
        None
    };

    Ok(BacktestResponse {
        start_date: actual_start,
        end_date: actual_end,
        trading_days: common_dates.len(),
        years,
        initial_capital: req.initial_capital,
        risk_free_rate: rf_schedule.as_rate(),
        risk_free_rate_pct: effective_rf_pct,
        limiting_ticker,
        ticker_coverage,
        portfolio: PortfolioResult {
            label: spec.name,
            allocations: effective_allocs,
            rebalance_count,
            rebalance_events,
            realized_gains,
            tax_drag_summary: tax_tracker.map(|t| t.summary()),
            expense_ratio_pct: portfolio_expense_ratio,
            metrics: port_metrics,
            strategies: strategy_names,
            strategy_telemetry,
        },
        benchmarks,
        series,
        benchmark_series,
        dca_summary,
    })
}

/// Compacts daily strategy telemetry to at most `max_points` entries while preserving first/last
/// dates and prioritizing trend exposure transitions (plus the immediately preceding day).
fn compact_strategy_telemetry(
    mut points: Vec<StrategyTelemetryPoint>,
    max_points: usize,
) -> Vec<StrategyTelemetryPoint> {
    if max_points == 0 {
        return Vec::new();
    }
    let n = points.len();
    if n <= max_points {
        return points;
    }
    if max_points == 1 {
        points.truncate(1);
        return points;
    }

    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;

    for i in 1..n {
        let prev = &points[i - 1];
        let cur = &points[i];
        let trend_changed = (cur.trend_exposure - prev.trend_exposure).abs()
            > TELEMETRY_CHANGE_EPSILON
            || cur.ticker_trend_exposure != prev.ticker_trend_exposure;
        if trend_changed {
            keep[i - 1] = true;
            keep[i] = true;
        }
    }

    let stride = (n as f64 / max_points as f64).ceil().max(1.0) as usize;
    for i in (0..n).step_by(stride) {
        keep[i] = true;
    }

    let kept_indices: Vec<usize> = keep
        .iter()
        .enumerate()
        .filter_map(|(i, &k)| k.then_some(i))
        .collect();

    // Enforce the hard upper bound `output.len() <= max_points` even when daily trend flips
    // exceed the budget, always keeping the first and last dates.
    let final_keep = if kept_indices.len() <= max_points {
        keep
    } else {
        let mut bounded = vec![false; n];
        let last_kept = kept_indices.len() - 1;
        bounded[kept_indices[0]] = true;
        bounded[kept_indices[last_kept]] = true;
        for slot in 1..(max_points - 1) {
            let pick = (slot * last_kept) / (max_points - 1);
            bounded[kept_indices[pick]] = true;
        }
        bounded
    };

    points
        .into_iter()
        .enumerate()
        .filter_map(|(i, pt)| final_keep[i].then_some(pt))
        .collect()
}

/// Computes full-history metrics and aligned daily series for all built-in market benchmarks
/// without running a dummy portfolio simulation (backing `GET /api/benchmarks`).
///
/// # Errors
///
/// Returns [`BacktestError::InsufficientData`] if no built-in benchmark has at least 2 daily bars.
pub fn build_benchmarks_response(
    initial_capital: f64,
    rf_schedule: RiskFreeSchedule<'_>,
    market_data: &MarketData,
) -> Result<BenchmarksResponse, BacktestError> {
    let bars_by_ticker = &market_data.bars_by_ticker;
    let mut benchmarks = Vec::with_capacity(BENCHMARKS.len());
    let mut bench_value_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_dd_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_div_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut all_series_dates: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();

    for bench in BENCHMARKS {
        let Some(bars) = bars_by_ticker.get(bench.ticker) else {
            continue;
        };
        if bars.len() < 2 {
            continue;
        }
        let b_dates: Vec<String> = bars.iter().map(|b| b.date.clone()).collect();
        for b in bars {
            all_series_dates.insert(b.date.as_str());
        }
        let base_price = bars[0].adj_close;
        let b_values: Vec<f64> = bars
            .iter()
            .map(|b| initial_capital * (b.adj_close / base_price))
            .collect();
        let b_rf_pcts = rf_schedule.daily_rates_for_dates(&b_dates);
        let MetricsOutput {
            metrics: mut b_metrics,
            drawdowns: b_dds,
        } = compute_metrics_with_rf(&b_dates, &b_values, &b_rf_pcts)?;
        let b_div_map = extract_daily_dividend_yields(bars.iter());
        let b_daily_divs: Vec<f64> = b_dates
            .iter()
            .map(|d| b_div_map.get(d.as_str()).copied().unwrap_or(0.0))
            .collect();
        b_metrics.dividend_yield = annualized_dividend_yield(&b_dates, &b_daily_divs);

        let mut v_map = HashMap::with_capacity(bars.len());
        let mut dd_map = HashMap::with_capacity(bars.len());
        for ((b, &v), &dd) in bars.iter().zip(b_values.iter()).zip(b_dds.iter()) {
            v_map.insert(b.date.as_str(), v);
            dd_map.insert(b.date.as_str(), dd);
        }
        bench_value_lookup.insert(bench.ticker, v_map);
        bench_dd_lookup.insert(bench.ticker, dd_map);
        bench_div_lookup.insert(bench.ticker, b_div_map);

        if let (Some(b_start), Some(b_end)) = (b_dates.first(), b_dates.last()) {
            benchmarks.push(BenchmarkResult {
                ticker: bench.ticker.to_string(),
                label: bench.label.to_string(),
                description: bench.description.to_string(),
                start_date: b_start.clone(),
                end_date: b_end.clone(),
                same_window: true,
                expense_ratio_pct: crate::fees::known_etf_expense_ratio(bench.ticker),
                metrics: b_metrics,
                allocations: vec![AllocationInput {
                    ticker: bench.ticker.to_string(),
                    weight: 100.0,
                }],
            });
        }
    }

    if benchmarks.is_empty() || all_series_dates.len() < 2 {
        return Err(BacktestError::InsufficientData(
            "Insufficient historical data for built-in benchmarks.".to_string(),
        ));
    }

    let series_dates: Vec<String> = all_series_dates.into_iter().map(str::to_string).collect();
    let series_rf_pcts = rf_schedule.daily_rates_for_dates(&series_dates);
    let effective_rf_pct = if series_rf_pcts.is_empty() {
        rf_schedule.fallback_pct()
    } else {
        series_rf_pcts.iter().sum::<f64>() / (series_rf_pcts.len() as f64)
    };

    let mut series = Vec::with_capacity(series_dates.len());
    for (idx, date) in series_dates.iter().enumerate() {
        let date_str = date.as_str();
        let mut bench_vals = BTreeMap::new();
        let mut bench_dds = BTreeMap::new();
        let mut bench_divs = BTreeMap::new();
        for b in &benchmarks {
            let b_ticker = b.ticker.as_str();
            if let Some(&v) = bench_value_lookup
                .get(b_ticker)
                .and_then(|m| m.get(date_str))
            {
                bench_vals.insert(b.ticker.clone(), v);
            }
            if let Some(&d) = bench_dd_lookup.get(b_ticker).and_then(|m| m.get(date_str)) {
                bench_dds.insert(b.ticker.clone(), d);
            }
            if let Some(&dy) = bench_div_lookup.get(b_ticker).and_then(|m| m.get(date_str)) {
                bench_divs.insert(b.ticker.clone(), dy);
            }
        }
        series.push(BenchmarkPoint {
            date: date.clone(),
            benchmarks: bench_vals,
            benchmark_dds: bench_dds,
            benchmarks_dca: BTreeMap::new(),
            rf_pct: Some(series_rf_pcts[idx]),
            benchmark_divs: bench_divs,
        });
    }

    let start_date = series_dates.first().cloned().unwrap_or_default();
    let end_date = series_dates.last().cloned().unwrap_or_default();

    Ok(BenchmarksResponse {
        start_date,
        end_date,
        initial_capital,
        risk_free_rate: rf_schedule.as_rate(),
        risk_free_rate_pct: effective_rf_pct,
        benchmarks,
        series,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TickerCoverage;

    fn make_bars(pairs: &[(&str, f64)]) -> Vec<DailyBar> {
        pairs
            .iter()
            .map(|(d, p)| DailyBar {
                date: d.to_string(),
                close: *p,
                adj_close: *p,
            })
            .collect()
    }

    fn flat_portfolio(allocs: &[(&str, f64)], rebalance_pct: Option<f64>) -> Portfolio {
        let inputs: Vec<AllocationInput> = allocs
            .iter()
            .map(|(t, w)| AllocationInput {
                ticker: (*t).to_string(),
                weight: *w,
            })
            .collect();
        Portfolio::from_flat("Test Portfolio", &inputs, rebalance_pct)
    }

    #[test]
    fn validates_allocations_sum_to_100() {
        let bad = BacktestRequest {
            portfolio: flat_portfolio(&[("VT", 60.0), ("GLDM", 30.0)], Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        assert!(validate_portfolio_request(&bad).is_err());

        let good = BacktestRequest {
            portfolio: flat_portfolio(&[("vt", 60.0), ("gldm", 30.0), ("ibit", 10.0)], Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let norm = validate_portfolio_request(&good).unwrap();
        let tickers: Vec<String> = norm
            .effective_leaf_allocations()
            .into_iter()
            .map(|a| a.ticker)
            .collect();
        assert_eq!(tickers, vec!["GLDM", "IBIT", "VT"]);
    }

    #[test]
    fn backtest_request_required_tickers_deduplicates_portfolio_benchmarks_and_irx() {
        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("SPY", 60.0), ("GLDM", 40.0)], None),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let validated = validate_portfolio_request(&req).unwrap();
        let tickers = req.required_tickers(&validated);
        assert_eq!(tickers, vec!["GLDM", "SPY", "VT", "AOR", "QQQ", "^IRX"]);

        let minimal = BacktestRequest {
            include_benchmarks: false,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 4.0 },
            ..req
        };
        assert_eq!(minimal.required_tickers(&validated), vec!["GLDM", "SPY"]);
    }

    #[test]
    fn triggers_rebalance_at_three_percent_drift() {
        // 50/50 portfolio between A and B.
        // Day 0: A=100, B=100 -> 5000 each -> 50/50
        // Day 1: A=108, B=100 -> A=5400, B=5000, total=10400 -> A=51.92% (drift 1.92% < 3%, NO rebalance)
        // Day 2: A=115, B=100 -> A=5750, B=5000, total=10750 -> A=53.49% (drift 3.49% >= 3%, REBALANCE!)
        //   After rebalance: A=5375 (46.73913 shares), B=5375 (53.75 shares)
        // Day 3: A=100, B=100 -> A=4673.913, B=5375 -> total=10048.913 (rebalancing locked in profit!)
        let bars = HashMap::from([
            (
                "A".into(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-03", 108.0),
                    ("2024-01-04", 115.0),
                    ("2024-01-05", 100.0),
                ]),
            ),
            (
                "B".into(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-03", 100.0),
                    ("2024-01-04", 100.0),
                    ("2024-01-05", 100.0),
                ]),
            ),
        ]);
        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("A", 50.0), ("B", 50.0)], Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).unwrap();
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .unwrap();
        let events = resp.portfolio.rebalance_events;

        // Day 1 drift is +1.92% (<3%, no rebalance)
        // Day 2 drift is +3.49% (>=3%, rebalance #1)
        // Day 3 drops back to 100 -> A weight is 46.51%, drift -3.49% (>=3%, rebalance #2)
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].date, "2024-01-04");
        assert_eq!(events[0].triggers[0].label(), "A");
        assert!(events[0].triggers[0].drift_pct().expect("drift") > 3.0);
        assert_eq!(events[1].date, "2024-01-05");
        assert!(events[1].triggers[0].drift_pct().expect("drift").abs() > 3.0);
        assert!((resp.portfolio.metrics.final_value - 10_048.91304347826).abs() < 1e-6);
    }

    #[test]
    fn starts_from_youngest_ticker_and_computes_metrics() {
        let mut bars = HashMap::new();
        bars.insert(
            "OLD".into(),
            make_bars(&[
                ("2023-01-01", 80.0),
                ("2024-01-01", 100.0),
                ("2024-07-01", 120.0),
                ("2025-01-01", 110.0),
            ]),
        );
        bars.insert(
            "YOUNG".into(),
            make_bars(&[
                ("2024-01-01", 50.0),
                ("2024-07-01", 50.0),
                ("2025-01-01", 60.0),
            ]),
        );
        bars.insert(
            "VT".into(),
            make_bars(&[
                ("2023-01-01", 90.0),
                ("2024-01-01", 100.0),
                ("2024-07-01", 110.0),
                ("2025-01-01", 121.0),
            ]),
        );

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("OLD", 50.0), ("YOUNG", 50.0)], Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).unwrap();
        let res = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .unwrap();

        assert_eq!(res.limiting_ticker, "YOUNG");
        assert_eq!(res.start_date, "2024-01-01");
        assert_eq!(res.end_date, "2025-01-01");
        assert_eq!(res.benchmarks.len(), 1);
        assert_eq!(res.benchmarks[0].ticker, "VT");
        // VT went 100 -> 121 over 366 days (~1.002 years) -> CAGR ~ 20.95%
        assert!((res.benchmarks[0].metrics.total_return - 0.21).abs() < 1e-6);
        assert!((res.benchmarks[0].metrics.max_drawdown - 0.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_excessive_allocations_and_unbounded_capital() {
        let too_many: Vec<AllocationInput> = (0..=MAX_PORTFOLIO_ALLOCATIONS)
            .map(|i| AllocationInput {
                ticker: format!("T{i}"),
                weight: 100.0 / ((MAX_PORTFOLIO_ALLOCATIONS + 1) as f64),
            })
            .collect();
        let req = BacktestRequest {
            portfolio: Portfolio::from_flat("Too Many", &too_many, Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        assert!(validate_portfolio_request(&req).is_err());

        let huge_cap = BacktestRequest {
            portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
            initial_capital: 1e30,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        assert!(validate_portfolio_request(&huge_cap).is_err());
    }

    #[test]
    fn rejects_invalid_or_inverted_dates_and_subnormal_capital_during_validation() {
        let base_req = |start: Option<&str>, end: Option<&str>, capital: f64| BacktestRequest {
            portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
            initial_capital: capital,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: start.map(str::to_string),
            end_date: end.map(str::to_string),
        };

        assert!(matches!(
            validate_portfolio_request(&base_req(Some("not-a-date"), None, 10_000.0)),
            Err(BacktestError::InvalidDate {
                field: "start_date",
                ..
            })
        ));
        assert!(matches!(
            validate_portfolio_request(&base_req(None, Some("2025-99-99"), 10_000.0)),
            Err(BacktestError::InvalidDate {
                field: "end_date",
                ..
            })
        ));
        assert!(matches!(
            validate_portfolio_request(&base_req(Some("2025-01-01"), Some("2024-01-01"), 10_000.0)),
            Err(BacktestError::Validation(_))
        ));
        assert!(matches!(
            validate_portfolio_request(&base_req(None, None, 1e-323)),
            Err(BacktestError::Validation(_))
        ));
    }

    #[test]
    fn caps_serialized_rebalance_events_while_preserving_true_rebalance_count() {
        let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let days = MAX_REBALANCE_EVENTS + 20;
        let mut a_bars = Vec::with_capacity(days);
        let mut b_bars = Vec::with_capacity(days);
        for i in 0..days {
            let d = (start + chrono::Duration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            // Alternate price swings so every trading day drifts well beyond 0.1%
            let pa = if i % 2 == 0 { 100.0 } else { 110.0 };
            a_bars.push(DailyBar {
                date: d.clone(),
                close: pa,
                adj_close: pa,
            });
            b_bars.push(DailyBar {
                date: d,
                close: 100.0,
                adj_close: 100.0,
            });
        }
        let expected_last_date = a_bars.last().unwrap().date.clone();
        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("A", 50.0), ("B", 50.0)], Some(0.1)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let bars = HashMap::from([("A".into(), a_bars), ("B".into(), b_bars)]);
        let spec = validate_portfolio_request(&req).unwrap();
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .unwrap();
        assert_eq!(resp.portfolio.rebalance_count, days - 1);
        assert_eq!(resp.portfolio.rebalance_events.len(), MAX_REBALANCE_EVENTS);
        assert_eq!(
            resp.portfolio.rebalance_events.last().unwrap().date,
            expected_last_date,
            "when capped, rebalance_events must retain the most recent events"
        );
    }

    #[test]
    fn emits_only_standard_market_benchmarks() {
        let mut bars_by_ticker = HashMap::new();
        let mut coverage = HashMap::new();
        let dates = ["2024-01-02", "2024-01-03", "2024-01-04"];

        for ticker in ["VT", "AOR", "SPY", "QQQ"] {
            bars_by_ticker.insert(
                ticker.to_string(),
                dates
                    .iter()
                    .enumerate()
                    .map(|(i, &d)| DailyBar {
                        date: d.to_string(),
                        close: 100.0 + i as f64,
                        adj_close: 100.0 + i as f64,
                    })
                    .collect(),
            );
            coverage.insert(
                ticker.to_string(),
                TickerCoverage {
                    ticker: ticker.to_string(),
                    proxy_ticker: None,
                    name: Some(ticker.to_string()),
                    first_date: dates[0].to_string(),
                    last_date: dates[2].to_string(),
                    total_rows: dates.len(),
                    origin: crate::models::DataOrigin::Cache,
                },
            );
        }

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: true,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).unwrap();
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData {
                bars_by_ticker,
                coverage_by_ticker: coverage,
            },
        )
        .unwrap();

        let tickers: Vec<&str> = resp.benchmarks.iter().map(|b| b.ticker.as_str()).collect();
        assert_eq!(tickers, vec!["VT", "AOR", "SPY", "QQQ"]);
        assert_eq!(
            required_benchmark_tickers(),
            vec!["VT", "AOR", "SPY", "QQQ"]
        );
    }

    #[test]
    fn runs_recursive_portfolio_with_dca_and_populates_dual_twr_and_dollar_series() {
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

        let mut bars = HashMap::new();
        bars.insert(
            "SPY".to_string(),
            make_bars(&[
                ("2024-01-30", 100.0),
                ("2024-01-31", 100.0),
                ("2024-02-01", 100.0),
                ("2024-02-02", 110.0),
            ]),
        );
        bars.insert(
            "GLDM".to_string(),
            make_bars(&[
                ("2024-01-30", 100.0),
                ("2024-01-31", 100.0),
                ("2024-02-01", 100.0),
                ("2024-02-02", 100.0),
            ]),
        );

        let port_b = Portfolio {
            name: "B".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "SPY".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![],
        };
        let port_c = Portfolio {
            name: "C".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "GLDM".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![],
        };
        let root = Portfolio {
            name: "50/50 B+C + DCA".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(port_b),
                    },
                    weight: 50.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(port_c),
                    },
                    weight: 50.0,
                },
            ],
            strategies: vec![
                Strategy::DriftBandRebalance {
                    name: "Drift Band ±2%".to_string(),
                    threshold_pct: 2.0,
                },
                Strategy::Dca {
                    name: "Monthly +$1k".to_string(),
                    direction: CashFlowDirection::Contribute,
                    amount: 1_000.0,
                    frequency: DcaFrequency::Monthly,
                },
            ],
        };

        let req = BacktestRequest {
            portfolio: root,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid recursive request");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("backtest");

        let dca = resp.dca_summary.expect("dca_summary present");
        assert!((dca.total_contributed - 1_000.0).abs() < 1e-6);
        assert!((dca.net_invested - 11_000.0).abs() < 1e-6);
        // Day 2 adds $1,000 -> $5,500 SPY + $5,500 GLDM; Day 3 SPY +10% -> $6,050 + $5,500 = $11,550
        assert!((dca.ending_value - 11_550.0).abs() < 1e-6);
        // TWR stays at $10,500 (+5% return undistorted by the $1,000 contribution!)
        assert!((resp.portfolio.metrics.final_value - 10_500.0).abs() < 1e-6);
        // SPY benchmark DCA also received the exact same +$1,000 on Feb 1 -> $11,000 * 1.10 = $12,100
        assert!((dca.benchmark_ending_values["SPY"] - 12_100.0).abs() < 1e-6);
        assert!(
            resp.portfolio
                .rebalance_events
                .iter()
                .any(|e| !e.trades.is_empty()),
            "rebalance events should expose netted trades"
        );
    }

    #[test]
    fn subportfolio_trend_strategy_reduces_drawdown_in_downtrend() {
        use crate::models::TrendRebalanceFreq;
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::Strategy;

        let bars = HashMap::from([(
            "SPY".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 95.0),
                ("2024-01-04", 90.0),
                ("2024-01-05", 70.0),
                ("2024-01-08", 50.0),
            ]),
        )]);

        let trend_spec = Portfolio {
            name: "SPY Trend".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "SPY".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![Strategy::TrendFollowing {
                name: "Fast Trend".to_string(),
                fast_lookback_days: 1,
                slow_lookback_days: 2,
                check_frequency: TrendRebalanceFreq::Daily,
                cash_ticker: None,
            }],
        };

        let req = BacktestRequest {
            portfolio: trend_spec,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        // Day 1 (95): fast(1d) turns negative -> 50% cash ($4,750 cash + $4,750 SPY).
        // Day 2 (90): both fast(1d) and slow(2d) negative -> exits remaining SPY at $9,250 total,
        // avoiding the crash to 50 (-50% buy-and-hold vs -7.5% trend!).
        assert!(
            resp.portfolio.metrics.max_drawdown > -0.10,
            "expected trend to cap drawdown near -7.5%, got {}",
            resp.portfolio.metrics.max_drawdown
        );
        assert!((resp.portfolio.metrics.final_value - 9_250.0).abs() < 1e-6);
    }

    #[test]
    fn trend_strategy_uses_pre_start_price_history_when_window_starts_later() {
        use crate::models::TrendRebalanceFreq;
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::Strategy;

        // SPY has pre-start downtrend history (2024-01-02..04); YOUNG only starts 2024-01-05
        let bars = HashMap::from([
            (
                "SPY".to_string(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-03", 95.0),
                    ("2024-01-04", 90.0),
                    ("2024-01-05", 85.0), // sim start: SPY is already below both 1d (90) and 2d (95)
                    ("2024-01-08", 50.0), // crashes -41% next day -> trend should already be 100% cash!
                ]),
            ),
            (
                "YOUNG".to_string(),
                make_bars(&[("2024-01-05", 100.0), ("2024-01-08", 100.0)]),
            ),
        ]);

        let trend_sleeve = Portfolio {
            name: "SPY Trend".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "SPY".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![Strategy::TrendFollowing {
                name: "Trend 1/2".to_string(),
                fast_lookback_days: 1,
                slow_lookback_days: 2,
                check_frequency: TrendRebalanceFreq::Daily,
                cash_ticker: None,
            }],
        };

        let root = Portfolio {
            name: "50/50 Blend".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "YOUNG".to_string(),
                    },
                    weight: 50.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Portfolio {
                        portfolio: Box::new(trend_sleeve),
                    },
                    weight: 50.0,
                },
            ],
            strategies: vec![],
        };

        let req = BacktestRequest {
            portfolio: root,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        // On 2024-01-05 (day 0), SPY Trend sees pre-start bars 100->95->90->85 and exits to 100% cash
        // immediately, so on 2024-01-08 when SPY drops 85->50, portfolio value remains $10,000!
        assert!(
            (resp.portfolio.metrics.final_value - 10_000.0).abs() < 1e-6,
            "expected $10,000 with pre-start lookback, got {}",
            resp.portfolio.metrics.final_value
        );
    }

    #[test]
    fn historical_irx_curve_drives_time_varying_cash_yield_and_sharpe() {
        use crate::models::TrendRebalanceFreq;
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::Strategy;

        // SPY falls continuously so Trend immediately exits to 100% cash on day 0 using pre-start bars.
        // ^IRX jumps from 0% to 10% partway through (with a bond-holiday gap on 2024-01-08 to verify forward-fill).
        let bars = HashMap::from([
            (
                "SPY".to_string(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-03", 95.0),
                    ("2024-01-04", 90.0),
                    ("2024-01-05", 85.0), // sim start: exits to 100% cash immediately
                    ("2024-01-08", 80.0), // bond holiday -> forward-fills 2024-01-05 ^IRX (0%)
                    ("2024-01-09", 78.0), // ^IRX = 10%
                    ("2024-01-10", 76.0), // earns overnight 10%/252 on cash!
                ]),
            ),
            (
                "^IRX".to_string(),
                make_bars(&[
                    ("2024-01-05", 0.0),
                    ("2024-01-09", 10.0),
                    ("2024-01-10", 10.0),
                ]),
            ),
        ]);

        let spec_input = Portfolio {
            name: "Cash Trend".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "SPY".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![Strategy::TrendFollowing {
                name: "Trend 1/2".to_string(),
                fast_lookback_days: 1,
                slow_lookback_days: 2,
                check_frequency: TrendRebalanceFreq::Daily,
                cash_ticker: None,
            }],
        };

        let hist_req = BacktestRequest {
            portfolio: spec_input.clone(),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Historical,
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: Some("2024-01-05".to_string()),
            end_date: None,
        };
        let fixed_req = BacktestRequest {
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            ..hist_req.clone()
        };

        let irx_bars = bars.get(RISK_FREE_RATE_TICKER).map(Vec::as_slice);
        let hist_spec = validate_portfolio_request(&hist_req).expect("valid");
        let hist_resp = run_portfolio_backtest(
            &hist_req,
            hist_spec,
            RiskFreeSchedule::from_rate(hist_req.risk_free_rate, irx_bars),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("hist run");

        let fixed_spec = validate_portfolio_request(&fixed_req).expect("valid");
        let fixed_resp = run_portfolio_backtest(
            &fixed_req,
            fixed_spec,
            RiskFreeSchedule::from_rate(fixed_req.risk_free_rate, irx_bars),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("fixed run");

        assert_eq!(hist_resp.risk_free_rate, RiskFreeRate::Historical);
        assert_eq!(
            fixed_resp.risk_free_rate,
            RiskFreeRate::Fixed { rate_pct: 0.0 }
        );
        // On 2024-01-05..09, ^IRX was 0% (including bond holiday 2024-01-08); only 2024-01-09 -> 2024-01-10 earns 10%/252!
        let expected_final = 10_000.0 * (1.0 + 0.10 / 252.0);
        assert!(
            (hist_resp.portfolio.metrics.final_value - expected_final).abs() < 1e-4,
            "expected {expected_final}, got {}",
            hist_resp.portfolio.metrics.final_value
        );
        // Series exposes daily rf_pct for frontend rebasing
        assert_eq!(hist_resp.series[0].rf_pct, Some(0.0));
        assert_eq!(hist_resp.series[1].rf_pct, Some(0.0)); // forward-filled on bond holiday
        assert_eq!(hist_resp.series[2].rf_pct, Some(10.0));
        // Effective average rf over [0, 0, 10, 10] = 5.0%
        assert!((hist_resp.risk_free_rate_pct - 5.0).abs() < 1e-6);
        // Fixed 0% earned $0 interest
        assert!((fixed_resp.portfolio.metrics.final_value - 10_000.0).abs() < 1e-6);
    }

    #[test]
    fn dca_money_weighted_metrics_cushion_drawdown_and_compute_exact_xirr_on_rebound() {
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

        // Price drops -50% on a month boundary (where +$10,000 DCA fires), then rebounds back to 100.
        // TWR CAGR is 0% (100 -> 50 -> 100) and TWR Max DD is -50%.
        // With +$10,000 invested at the bottom (price 50):
        //   - At trough: balance = $5,000 + $10,000 = $15,000 (wait: after deposit it's $15k, before deposit on prior day it's $5k;
        //     let's put an intermediate day at 75 then 50 on Feb 1 so DCA cushions the trough!).
        let bars = HashMap::from([(
            "SPY".to_string(),
            make_bars(&[
                ("2024-01-31", 100.0), // $10,000 initial (100 shares)
                ("2024-02-01", 50.0), // drops -50% -> $5,000 + $10,000 DCA = $15,000 (300 shares total!)
                ("2025-01-31", 100.0), // rebounds to 100 -> 300 shares = $30,000 on $20,000 invested!
            ]),
        )]);

        let root = Portfolio {
            name: "SPY Dip DCA".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "SPY".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![Strategy::Dca {
                name: "Monthly +$10k".to_string(),
                direction: CashFlowDirection::Contribute,
                amount: 10_000.0,
                frequency: DcaFrequency::Monthly,
            }],
        };

        let req = BacktestRequest {
            portfolio: root,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        // Time-weighted: 100 -> 50 -> 100 => 0% CAGR, -50% Max DD
        assert!(resp.portfolio.metrics.cagr.abs() < 1e-6);
        assert!((resp.portfolio.metrics.max_drawdown + 0.50).abs() < 1e-6);

        let dca = resp.dca_summary.expect("dca_summary present");
        let mw = dca
            .money_weighted_metrics
            .expect("money_weighted_metrics present");

        // Money-weighted: $10k on Jan 31 + $10k on Feb 1 + $10k on Jan 31 2025?
        // Wait: 2025-01-31 is ALSO a new month relative to 2024-02-01 -> +$10k on 2025-01-31 too ($40k ending on $30k invested!).
        // Either way, money-weighted XIRR must be strongly positive (> +40%!) and dollar Max DD cushioned (> -50%, in fact 0% since $10k -> $15k -> $40k!).
        assert!(
            mw.cagr > 0.40,
            "expected strong positive XIRR from dip-buying, got {}",
            mw.cagr
        );
        assert!(
            mw.max_drawdown > resp.portfolio.metrics.max_drawdown,
            "expected DCA inflows to cushion dollar max drawdown ({} vs TWR {})",
            mw.max_drawdown,
            resp.portfolio.metrics.max_drawdown
        );
        let expected_mw_sharpe = resp.portfolio.metrics.sharpe_ratio
            + (mw.cagr - resp.portfolio.metrics.cagr)
                / resp.portfolio.metrics.annualized_volatility;
        assert!(
            mw.sharpe_ratio > resp.portfolio.metrics.sharpe_ratio
                && (mw.sharpe_ratio - expected_mw_sharpe).abs() < 1e-9,
            "expected XIRR-adjusted MW Sharpe ({expected_mw_sharpe}), got {} (TWR {})",
            mw.sharpe_ratio,
            resp.portfolio.metrics.sharpe_ratio
        );
        assert!(
            (mw.annualized_volatility - resp.portfolio.metrics.annualized_volatility).abs() < 1e-12
        );
        assert!((mw.final_value - dca.ending_value).abs() < 1e-6);
        assert!(resp.series.iter().all(|pt| pt.dca_dd.is_some()));

        // Direct algebraic check on compute_xirr: $10k for 2y + $10k for 1y = $30k -> r = (-1 + sqrt(13))/2 ≈ 30.2776%
        let xirr = compute_xirr(
            &[("2022-01-01", 10_000.0), ("2023-01-01", 10_000.0)],
            "2024-01-01",
            30_000.0,
        )
        .expect("exact xirr");
        let expected = (-1.0 + 13.0_f64.sqrt()) / 2.0 - 1.0;
        assert!(
            (xirr - expected).abs() < 1e-3,
            "expected XIRR ~{expected:.4}, got {xirr:.4}"
        );
    }

    #[test]
    fn emits_full_benchmark_history_outside_portfolio_window_when_unaligned() {
        // Portfolio ticker YOUNG starts in 2024, while benchmark SPY starts in 2020.
        // With align_to_benchmarks = false and no date filters, series must include all
        // available SPY dates so the frontend can filter the graph to any date range client-side.
        let bars = HashMap::from([
            (
                "YOUNG".to_string(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-03", 105.0),
                    ("2024-01-04", 110.0),
                ]),
            ),
            (
                "SPY".to_string(),
                make_bars(&[
                    ("2020-01-02", 300.0),
                    ("2022-01-03", 450.0),
                    ("2024-01-02", 470.0),
                    ("2024-01-03", 475.0),
                    ("2024-01-04", 480.0),
                ]),
            ),
        ]);

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("YOUNG", 100.0)], None),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 2.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(2.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        // Portfolio metadata still reflects YOUNG's actual window
        assert_eq!(resp.start_date, "2024-01-02");
        assert_eq!(resp.end_date, "2024-01-04");

        // Portfolio series covers YOUNG's actual window; benchmark_series carries full SPY history back to 2020-01-02
        assert_eq!(resp.series.len(), 3);
        assert_eq!(resp.series[0].date, "2024-01-02");
        assert_eq!(resp.benchmark_series.len(), 5);
        assert_eq!(resp.benchmark_series[0].date, "2020-01-02");
        assert!(resp.benchmark_series[0].benchmarks.contains_key("SPY"));
        assert_eq!(resp.benchmark_series[0].rf_pct, Some(2.0));
        // SPY benchmark metadata reflects its own full history
        let spy = resp
            .benchmarks
            .iter()
            .find(|b| b.ticker == "SPY")
            .expect("SPY benchmark");
        assert_eq!(spy.start_date, "2020-01-02");
        assert_eq!(spy.end_date, "2024-01-04");
        assert!(!spy.same_window);
    }

    #[test]
    fn dca_contributions_do_not_increment_rebalance_count_when_rebalance_strategy_does_not_trigger()
    {
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

        // 50/50 AAA/BBB with ±5% Drift Band Rebalance AND Weekly +$100 DCA across 4 weeks:
        // - Weeks 2 and 3 keep prices flat (0% drift) while weekly +$100 DCA deposits fire.
        // - Week 4 moves AAA up +30% (breaching the ±5% drift band -> 1 real rebalance).
        // Requirement: DCA cash-flow deployments must NOT inflate rebalance_count or rebalance_events.
        let bars = HashMap::from([
            (
                "AAA".to_string(),
                make_bars(&[
                    ("2024-01-02", 100.0), // Week 1 (sim start)
                    ("2024-01-08", 100.0), // Week 2: DCA fires, 0% drift
                    ("2024-01-15", 100.0), // Week 3: DCA fires, 0% drift
                    ("2024-01-22", 130.0), // Week 4: DCA fires AND ±5% drift breached!
                ]),
            ),
            (
                "BBB".to_string(),
                make_bars(&[
                    ("2024-01-02", 100.0),
                    ("2024-01-08", 100.0),
                    ("2024-01-15", 100.0),
                    ("2024-01-22", 100.0),
                ]),
            ),
        ]);

        let root = Portfolio {
            name: "50/50 Drift + DCA".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "AAA".to_string(),
                    },
                    weight: 50.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "BBB".to_string(),
                    },
                    weight: 50.0,
                },
            ],
            strategies: vec![
                Strategy::DriftBandRebalance {
                    name: "Drift ±5%".to_string(),
                    threshold_pct: 5.0,
                },
                Strategy::Dca {
                    name: "Weekly +$100 DCA".to_string(),
                    direction: CashFlowDirection::Contribute,
                    amount: 100.0,
                    frequency: DcaFrequency::Weekly,
                },
            ],
        };

        let req = BacktestRequest {
            portfolio: root,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        // All 3 weekly DCA contributions ($300 total) were invested
        let dca = resp.dca_summary.expect("dca_summary present");
        assert!((dca.total_contributed - 300.0).abs() < 1e-6);

        // Only the single ±5% drift-band execution on 2024-01-22 counts as a rebalance
        assert_eq!(
            resp.portfolio.rebalance_count, 1,
            "expected only 1 drift-band rebalance (not 3 DCA deposits), got {}",
            resp.portfolio.rebalance_count
        );
        assert_eq!(resp.portfolio.rebalance_events.len(), 1);
        assert_eq!(resp.portfolio.rebalance_events[0].date, "2024-01-22");
        assert!(matches!(
            resp.portfolio.rebalance_events[0].triggers.as_slice(),
            [crate::portfolio::RebalanceTrigger::DriftBand { ticker, .. }] if ticker == "AAA"
        ));
    }

    #[test]
    fn trend_following_trades_record_signal_rebalances_and_cash_weights_without_counting_dca_days()
    {
        use crate::models::{DailyBar, TrendRebalanceFreq};
        use crate::portfolio::{AllocationTarget, PortfolioSlice, RebalanceTrigger};
        use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};
        use chrono::Datelike;

        // Build 30 trading days (~6 weeks):
        // - Days 0..14: AAA steadily rises (in uptrend -> 100% AAA, 0% CASH)
        // - Days 15..29: AAA drops sharply below both 3d and 6d moving averages (risk-off -> 0% AAA, 100% CASH)
        // Attach TrendFollowing (weekly) + RiskParity (weekly) + Weekly +$100 DCA.
        let start = NaiveDate::from_ymd_opt(2024, 1, 2).expect("valid date");
        let mut aaa_bars = Vec::new();
        let mut bbb_bars = Vec::new();
        let mut cur = start;
        let mut day_idx = 0usize;
        while day_idx < 30 {
            if cur.weekday() != chrono::Weekday::Sat && cur.weekday() != chrono::Weekday::Sun {
                let date_str = cur.format("%Y-%m-%d").to_string();
                let aaa_price = if day_idx < 15 {
                    100.0 + day_idx as f64 * 2.0
                } else {
                    128.0 - (day_idx - 14) as f64 * 5.0
                };
                // BBB rises mildly with lower vol so RiskParity adjusts weights while AAA flips risk-off
                let bbb_price = 100.0 + day_idx as f64 * 0.5;
                aaa_bars.push(DailyBar {
                    date: date_str.clone(),
                    close: aaa_price,
                    adj_close: aaa_price,
                });
                bbb_bars.push(DailyBar {
                    date: date_str,
                    close: bbb_price,
                    adj_close: bbb_price,
                });
                day_idx += 1;
            }
            cur += chrono::Duration::days(1);
        }

        let bars = HashMap::from([
            ("AAA".to_string(), aaa_bars.clone()),
            ("BBB".to_string(), bbb_bars.clone()),
        ]);

        let trend_spec = Strategy::TrendFollowing {
            name: "Dual Trend 3/6".to_string(),
            fast_lookback_days: 3,
            slow_lookback_days: 6,
            check_frequency: TrendRebalanceFreq::Weekly,
            cash_ticker: None,
        };
        let rp_spec = Strategy::RiskParity {
            name: "Risk Parity 5d".to_string(),
            vol_lookback_days: 5,
            check_frequency: TrendRebalanceFreq::Weekly,
        };
        let dca_spec = Strategy::Dca {
            name: "Weekly +$100 DCA".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 100.0,
            frequency: DcaFrequency::Weekly,
        };

        // Run WITHOUT DCA first
        let req_no_dca = BacktestRequest {
            portfolio: Portfolio {
                name: "Trend Test".to_string(),
                slices: vec![
                    PortfolioSlice {
                        target: AllocationTarget::Ticker {
                            symbol: "AAA".to_string(),
                        },
                        weight: 50.0,
                    },
                    PortfolioSlice {
                        target: AllocationTarget::Ticker {
                            symbol: "BBB".to_string(),
                        },
                        weight: 50.0,
                    },
                ],
                strategies: vec![rp_spec.clone(), trend_spec.clone()],
            },
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec_no_dca = validate_portfolio_request(&req_no_dca).expect("valid");
        let resp_no_dca = run_portfolio_backtest(
            &req_no_dca,
            spec_no_dca,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        assert!(
            resp_no_dca.portfolio.rebalance_count > 0,
            "trend/risk-parity trades must be counted as rebalances"
        );
        // At least one rebalance event must carry BOTH RiskParity and TrendFollowing signal triggers
        // and reflect the shift into CASH when AAA flips risk-off
        let trend_event = resp_no_dca
            .portfolio
            .rebalance_events
            .iter()
            .find(|ev| {
                ev.triggers.contains(&RebalanceTrigger::Signal {
                    strategy: "Dual Trend 3/6".to_string(),
                })
            })
            .expect("expected a Dual Trend 3/6 signal trigger in rebalance_events");
        assert!(
            trend_event
                .weights_after
                .get("CASH")
                .copied()
                .unwrap_or(0.0)
                > 1.0,
            "risk-off trend trade should expose CASH weight in weights_after: {:?}",
            trend_event.weights_after
        );
        assert!(
            trend_event.triggers.contains(&RebalanceTrigger::Signal {
                strategy: "Risk Parity 5d".to_string(),
            }),
            "multi-strategy rebalance day should retain both Risk Parity and Trend triggers: {:?}",
            trend_event.triggers
        );

        // Now run with Trend Following + Weekly DCA (no Risk Parity, flat uptrend except one dip)
        // Verify DCA-only weeks do NOT count as rebalances and DCA never appears as a trigger
        let req_trend_plus_dca = BacktestRequest {
            portfolio: Portfolio {
                name: "Trend + DCA".to_string(),
                slices: vec![
                    PortfolioSlice {
                        target: AllocationTarget::Ticker {
                            symbol: "AAA".to_string(),
                        },
                        weight: 50.0,
                    },
                    PortfolioSlice {
                        target: AllocationTarget::Ticker {
                            symbol: "BBB".to_string(),
                        },
                        weight: 50.0,
                    },
                ],
                strategies: vec![trend_spec, dca_spec],
            },
            ..req_no_dca
        };
        let spec_trend_dca = validate_portfolio_request(&req_trend_plus_dca).expect("valid");
        let resp_trend_dca = run_portfolio_backtest(
            &req_trend_plus_dca,
            spec_trend_dca,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        let dca_summary = resp_trend_dca.dca_summary.expect("dca_summary present");
        assert!(
            dca_summary.total_contributed >= 400.0,
            "expected multiple weekly DCA contributions, got {}",
            dca_summary.total_contributed
        );
        // Trend only flips once (when AAA drops below its fast/slow SMAs); DCA-only weeks must NOT add events
        assert_eq!(
            resp_trend_dca.portfolio.rebalance_count, 1,
            "expected only the 1 trend regime-flip rebalance (excluding DCA-only weeks), got {}",
            resp_trend_dca.portfolio.rebalance_count
        );
        assert!(
            resp_trend_dca.portfolio.rebalance_events[0]
                .triggers
                .iter()
                .all(|t| matches!(t, RebalanceTrigger::Signal { strategy } if strategy == "Dual Trend 3/6")),
            "DCA must never appear in rebalance triggers: {:?}",
            resp_trend_dca.portfolio.rebalance_events[0].triggers
        );
    }

    #[test]
    fn realizes_short_and_long_term_gains_with_fifo_and_hifo_across_rebalances() {
        // Day 0 (2022-01-03): 50/50 AAA ($100) / BBB ($100) -> 50 sh AAA, 50 sh BBB
        // Day 1 (2022-06-01, 149d): AAA rises to $150 -> AAA weight = 60% (+10% drift -> rebalance #1)
        //   Sells 8.3333 sh AAA at $150 (basis $100, held 149d <= 365d) -> +$416.67 Short-Term gain!
        // Day 2 (2024-01-10, >365d): AAA rises to $240 -> AAA weight = 61.54% (+11.54% drift -> rebalance #2)
        //   Sells AAA at $240 (basis $100, held >365d) -> Long-Term gain!
        let bars = HashMap::from([
            (
                "AAA".to_string(),
                make_bars(&[
                    ("2022-01-03", 100.0),
                    ("2022-06-01", 150.0),
                    ("2024-01-10", 240.0),
                ]),
            ),
            (
                "BBB".to_string(),
                make_bars(&[
                    ("2022-01-03", 100.0),
                    ("2022-06-01", 100.0),
                    ("2024-01-10", 100.0),
                ]),
            ),
        ]);

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        assert_eq!(resp.portfolio.rebalance_events.len(), 2);
        assert_eq!(resp.portfolio.realized_gains.len(), 2);

        // Event 1 (149 days): pure short-term gain (~$416.67)
        let ev1 = resp.portfolio.rebalance_events[0]
            .realized_gains
            .expect("ev1 realized gains");
        assert!((ev1.fifo.short_term - 416.666_666_7).abs() < 1e-2);
        assert!(ev1.fifo.long_term.abs() < 1e-6);

        // Event 2 (>365 days): pure long-term gain
        let ev2 = resp.portfolio.rebalance_events[1]
            .realized_gains
            .expect("ev2 realized gains");
        assert!(ev2.fifo.short_term.abs() < 1e-6);
        assert!(ev2.fifo.long_term > 1_000.0);
    }

    #[test]
    fn tax_drag_deducts_annual_taxes_on_april_15_and_reduces_compounding_equity_and_twr() {
        // 50/50 AAA / BBB with ±5% drift band:
        // - 2022-01-03: $5,000 AAA ($100), $5,000 BBB ($100)
        // - 2022-06-01: AAA jumps to $150 -> rebalance sells 8.3333 sh AAA -> +$416.67 ST gain
        // - 2023-04-17 (first trading day >= Apr 15, 2023): pays 32% ST tax = $133.33 by selling
        //   shares pro-rata (which itself realizes a long-term gain on AAA held > 365 days!)
        // - 2024-04-15: pays 15% LT tax on the gain realized during the 2023-04-17 tax liquidation!
        let bars = HashMap::from([
            (
                "AAA".to_string(),
                make_bars(&[
                    ("2022-01-03", 100.0),
                    ("2022-06-01", 150.0),
                    ("2023-04-14", 150.0),
                    ("2023-04-17", 150.0),
                    ("2024-04-15", 150.0),
                    ("2024-04-16", 150.0),
                ]),
            ),
            (
                "BBB".to_string(),
                make_bars(&[
                    ("2022-01-03", 100.0),
                    ("2022-06-01", 100.0),
                    ("2023-04-14", 100.0),
                    ("2023-04-17", 100.0),
                    ("2024-04-15", 100.0),
                    ("2024-04-16", 100.0),
                ]),
            ),
        ]);

        let pre_tax_req = BacktestRequest {
            portfolio: flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        let pre_spec = validate_portfolio_request(&pre_tax_req).expect("valid pre-tax");
        let pre_resp = run_portfolio_backtest(
            &pre_tax_req,
            pre_spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("pre-tax run");

        let mut after_tax_portfolio = flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0));
        after_tax_portfolio
            .strategies
            .push(crate::strategy::Strategy::TaxDrag {
                name: "Tax Drag (FIFO 32/15/15%)".to_string(),
                lot_method: crate::tax::LotMethod::Fifo,
                short_term_rate_pct: 32.0,
                long_term_rate_pct: 15.0,
                dividend_rate_pct: 15.0,
            });
        let after_tax_req = BacktestRequest {
            portfolio: after_tax_portfolio,
            ..pre_tax_req
        };
        let after_spec = validate_portfolio_request(&after_tax_req).expect("valid after-tax");
        let after_resp = run_portfolio_backtest(
            &after_tax_req,
            after_spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars),
        )
        .expect("after-tax run");

        // Pre-tax has no tax drag summary; after-tax has 2 annual payments (2023-04-17 + 2024-04-15)
        assert!(pre_resp.portfolio.tax_drag_summary.is_none());
        let summary = after_resp
            .portfolio
            .tax_drag_summary
            .as_ref()
            .expect("tax drag summary");
        let expected_2022_st_tax = (416.666_666_666_7) * 0.32;
        assert!((summary.short_term_tax_paid - expected_2022_st_tax).abs() < 0.05);
        assert!(
            summary.long_term_tax_paid > 0.0,
            "selling appreciated AAA on 2023-04-17 to pay 2022 tax should incur LT tax on 2024-04-15"
        );
        assert_eq!(summary.tax_payments, 2);

        // Equity AND TWR (final_value, total_return, cagr) drop by total_tax_paid (not treated as DCA)
        assert!(after_resp.dca_summary.is_none());
        let pre_final = pre_resp.portfolio.metrics.final_value;
        let after_final = after_resp.portfolio.metrics.final_value;
        assert!((pre_final - after_final - summary.total_tax_paid).abs() < 0.05);
        assert!(after_resp.portfolio.metrics.cagr < pre_resp.portfolio.metrics.cagr);

        // April 15 tax payments are logged in rebalance_events with the TaxDrag strategy trigger
        assert!(
            after_resp
                .portfolio
                .rebalance_events
                .iter()
                .any(|ev| ev.date == "2023-04-17"
                    && ev.triggers.iter().any(|t| matches!(
                        t,
                        crate::portfolio::RebalanceTrigger::Signal { strategy }
                            if strategy == "Tax Drag (FIFO 32/15/15%)"
                    )))
        );
    }

    #[test]
    fn tax_drag_taxes_cash_dividends_on_april_15_even_without_rebalances() {
        // Pure buy-and-hold dividend ETF: $10,000 initial, 10% dividend on 2023-06-01 -> $1,000 cash div
        // (close stays $100, adj_close steps up so y = 0.10 -> cash_div = $1000 * 0.10/0.90 or
        // choose adj_close ratios so ex-div cash dividend is cleanly measurable).
        let div_bars = vec![
            DailyBar {
                date: "2023-01-03".to_string(),
                close: 100.0,
                adj_close: 90.0,
            },
            DailyBar {
                date: "2023-06-01".to_string(),
                close: 90.0,
                adj_close: 90.0, // m jumps from 0.90 to 1.00 -> y = 1 - 0.90/1.00 = 0.10 ($10/sh div!)
            },
            DailyBar {
                date: "2024-04-15".to_string(),
                close: 90.0,
                adj_close: 90.0,
            },
        ];
        let mut portfolio = flat_portfolio(&[("DIV", 100.0)], None);
        portfolio
            .strategies
            .push(crate::strategy::Strategy::TaxDrag {
                name: "Tax Drag (FIFO 32/15/15%)".to_string(),
                lot_method: crate::tax::LotMethod::Fifo,
                short_term_rate_pct: 32.0,
                long_term_rate_pct: 15.0,
                dividend_rate_pct: 20.0,
            });
        let req = BacktestRequest {
            portfolio,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(HashMap::from([("DIV".to_string(), div_bars)])),
        )
        .expect("run");

        let summary = resp
            .portfolio
            .tax_drag_summary
            .as_ref()
            .expect("tax drag summary");
        // Day 0: 100 sh at val price $100 (or equivalent). On 2023-06-01, ex-div 10% -> $1,000 div.
        // 20% dividend tax = $200 paid on 2024-04-15 -> final equity = $9,800.
        assert!((summary.dividend_tax_paid - 200.0).abs() < 0.05);
        assert!((summary.total_tax_paid - 200.0).abs() < 0.05);
        assert!((resp.portfolio.metrics.final_value - 9_800.0).abs() < 0.05);
    }

    #[test]
    fn tax_drag_rejects_nested_sub_portfolio_or_duplicate_tax_drag_strategies() {
        let tax_strat = crate::strategy::Strategy::TaxDrag {
            name: "Tax Drag".to_string(),
            lot_method: crate::tax::LotMethod::Fifo,
            short_term_rate_pct: 32.0,
            long_term_rate_pct: 15.0,
            dividend_rate_pct: 15.0,
        };

        // Duplicate on root -> rejected
        let mut dup_root = flat_portfolio(&[("SPY", 100.0)], None);
        dup_root.strategies.push(tax_strat.clone());
        dup_root.strategies.push(tax_strat.clone());
        let dup_req = BacktestRequest {
            portfolio: dup_root,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        assert!(validate_portfolio_request(&dup_req).is_err());

        // Attached to nested sub-portfolio -> rejected
        let mut child = flat_portfolio(&[("SPY", 100.0)], None);
        child.strategies.push(tax_strat);
        let parent = Portfolio {
            name: "Parent".to_string(),
            slices: vec![crate::portfolio::PortfolioSlice {
                target: crate::portfolio::AllocationTarget::Portfolio {
                    portfolio: Box::new(child),
                },
                weight: 100.0,
            }],
            strategies: Vec::new(),
        };
        let nested_req = BacktestRequest {
            portfolio: parent,
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        assert!(validate_portfolio_request(&nested_req).is_err());
    }

    #[test]
    fn include_benchmarks_false_omits_benchmarks_and_pre_portfolio_rows() {
        let bars = HashMap::from([
            (
                "SPY".to_string(),
                make_bars(&[
                    ("2020-01-02", 100.0),
                    ("2021-01-04", 120.0),
                    ("2024-01-02", 150.0),
                    ("2024-01-03", 155.0),
                ]),
            ),
            (
                "YOUNG".to_string(),
                make_bars(&[("2024-01-02", 10.0), ("2024-01-03", 11.0)]),
            ),
        ]);

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("YOUNG", 100.0)], None),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("run");

        assert!(resp.benchmarks.is_empty());
        assert!(resp.benchmark_series.is_empty());
        assert_eq!(resp.series.len(), 2);
        assert_eq!(resp.series[0].date, "2024-01-02");
        assert!((resp.portfolio.metrics.final_value - 11_000.0).abs() < 1e-6);
    }

    #[test]
    fn build_benchmarks_response_computes_full_history_without_dummy_portfolio() {
        let bars = HashMap::from([
            (
                "SPY".to_string(),
                make_bars(&[
                    ("2020-01-02", 100.0),
                    ("2021-01-04", 120.0),
                    ("2022-01-03", 150.0),
                ]),
            ),
            (
                "VT".to_string(),
                make_bars(&[("2021-01-04", 50.0), ("2022-01-03", 55.0)]),
            ),
        ]);

        let resp = build_benchmarks_response(
            10_000.0,
            RiskFreeSchedule::Constant(4.36),
            &MarketData::from_bars(bars),
        )
        .expect("benchmarks");
        assert_eq!(resp.start_date, "2020-01-02");
        assert_eq!(resp.end_date, "2022-01-03");
        assert_eq!(resp.benchmarks.len(), 2);
        assert_eq!(resp.series.len(), 3);
        assert!((resp.series[2].benchmarks["SPY"] - 15_000.0).abs() < 1e-6);
        assert!((resp.series[2].benchmarks["VT"] - 11_000.0).abs() < 1e-6);
    }

    #[test]
    fn risk_free_rate_enum_round_trips_json_and_validates_fixed_bounds() {
        let hist: RiskFreeRate = serde_json::from_str(r#"{"kind":"historical"}"#).expect("hist");
        assert_eq!(hist, RiskFreeRate::Historical);
        assert!(hist.is_historical());

        let fixed: RiskFreeRate =
            serde_json::from_str(r#"{"kind":"fixed","rate_pct":4.5}"#).expect("fixed");
        assert_eq!(fixed, RiskFreeRate::Fixed { rate_pct: 4.5 });
        assert!(!fixed.is_historical());

        let out_of_bounds = BacktestRequest {
            portfolio: flat_portfolio(&[("SPY", 100.0)], None),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 55.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
        };
        assert!(matches!(
            validate_portfolio_request(&out_of_bounds),
            Err(BacktestError::Validation(_))
        ));
    }

    #[test]
    fn dividend_yield_derived_from_adj_close_vs_close_weights_by_holdings_and_emits_sparse_series()
    {
        // Build a 1-year series where DIV pays four 1% quarterly distributions (encoded via
        // Yahoo-style backward adj_close ratio m_t = adj_close / close) while GOLD pays none.
        // Because close stays 100.0 and adj_close steps up its ratio on each ex-div date:
        // m_t goes: 0.99^4 -> 0.99^3 -> 0.99^2 -> 0.99 -> 1.00.
        let r = 0.99_f64;
        let div_bars = vec![
            DailyBar {
                date: "2024-01-02".into(),
                close: 100.0,
                adj_close: 100.0 * r.powi(4),
            },
            DailyBar {
                date: "2024-03-15".into(),
                close: 100.0,
                adj_close: 100.0 * r.powi(3),
            },
            DailyBar {
                date: "2024-06-15".into(),
                close: 100.0,
                adj_close: 100.0 * r.powi(2),
            },
            DailyBar {
                date: "2024-09-15".into(),
                close: 100.0,
                adj_close: 100.0 * r,
            },
            DailyBar {
                date: "2024-12-15".into(),
                close: 100.0,
                adj_close: 100.0,
            },
            DailyBar {
                date: "2025-01-02".into(),
                close: 100.0,
                adj_close: 100.0,
            },
        ];
        let gold_bars: Vec<DailyBar> = div_bars
            .iter()
            .map(|b| DailyBar {
                date: b.date.clone(),
                close: 100.0,
                adj_close: 100.0,
            })
            .collect();

        let bars = HashMap::from([
            ("DIV".to_string(), div_bars.clone()),
            ("GOLD".to_string(), gold_bars),
            ("SPY".to_string(), div_bars),
        ]);

        let req = BacktestRequest {
            portfolio: flat_portfolio(&[("DIV", 50.0), ("GOLD", 50.0)], Some(0.5)),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).expect("valid");
        let resp = run_portfolio_backtest(
            &req,
            spec,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars.clone()),
        )
        .expect("backtest");

        // 50% weight in a ~4%/yr yielding ETF -> ~2.0%/yr portfolio dividend yield.
        assert!(
            (resp.portfolio.metrics.dividend_yield - 0.02).abs() < 0.001,
            "expected ~2.0% portfolio dividend yield, got {:.4}",
            resp.portfolio.metrics.dividend_yield
        );
        // Sparse daily div_yield should only appear on the 4 ex-dividend dates.
        let non_empty_div_days: Vec<&str> = resp
            .series
            .iter()
            .filter(|pt| pt.div_yield.is_some())
            .map(|pt| pt.date.as_str())
            .collect();
        assert_eq!(
            non_empty_div_days,
            vec!["2024-03-15", "2024-06-15", "2024-09-15", "2024-12-15"]
        );

        // Benchmark SPY (100% DIV series) yields ~4.0%/yr and emits sparse benchmark_divs.
        let spy_bench = resp
            .benchmarks
            .iter()
            .find(|b| b.ticker == "SPY")
            .expect("SPY benchmark");
        assert!(
            (spy_bench.metrics.dividend_yield - 0.04).abs() < 0.001,
            "expected ~4.0% SPY dividend yield, got {:.4}",
            spy_bench.metrics.dividend_yield
        );
        let spy_div_days: Vec<&str> = resp
            .benchmark_series
            .iter()
            .filter(|pt| pt.benchmark_divs.contains_key("SPY"))
            .map(|pt| pt.date.as_str())
            .collect();
        assert_eq!(
            spy_div_days,
            vec!["2024-03-15", "2024-06-15", "2024-09-15", "2024-12-15"]
        );

        // Standalone build_benchmarks_response matches.
        let bench_resp = build_benchmarks_response(
            10_000.0,
            RiskFreeSchedule::Constant(0.0),
            &MarketData::from_bars(bars),
        )
        .expect("benchmarks");
        let standalone_spy = bench_resp
            .benchmarks
            .iter()
            .find(|b| b.ticker == "SPY")
            .expect("SPY");
        assert!((standalone_spy.metrics.dividend_yield - 0.04).abs() < 0.001);
        assert_eq!(
            bench_resp
                .series
                .iter()
                .filter(|pt| pt.benchmark_divs.contains_key("SPY"))
                .count(),
            4
        );
    }

    #[test]
    fn extract_daily_dividend_yields_ignores_rounding_dips_and_non_dividend_series() {
        let bars = [
            DailyBar {
                date: "2024-01-02".into(),
                close: 100.0,
                adj_close: 95.0,
            },
            // Tiny downward rounding dip followed by recovery should produce zero dividend.
            DailyBar {
                date: "2024-01-03".into(),
                close: 100.0,
                adj_close: 94.999,
            },
            DailyBar {
                date: "2024-01-04".into(),
                close: 100.0,
                adj_close: 95.0,
            },
            // Genuine 2% ex-dividend distribution (m jumps from 0.95 to 0.95 / 0.98).
            DailyBar {
                date: "2024-01-05".into(),
                close: 100.0,
                adj_close: 95.0 / 0.98,
            },
        ];

        let yields = extract_daily_dividend_yields(bars.iter());
        assert_eq!(yields.len(), 1);
        assert!((yields["2024-01-05"] - 0.02).abs() < 1e-9);

        let no_div = make_bars(&[("2024-01-02", 100.0), ("2024-06-03", 120.0)]);
        assert!(extract_daily_dividend_yields(no_div.iter()).is_empty());
    }

    #[test]
    fn emits_strategy_telemetry_for_trend_and_vol_target_and_omits_it_for_drift_only() {
        use crate::models::TrendRebalanceFreq;
        use crate::portfolio::{AllocationTarget, PortfolioSlice};
        use crate::strategy::Strategy;
        use chrono::{Datelike, Weekday};

        // 40 days: rising uptrend (days 0..20) then sharp crash (days 20..40) so dual trend flips 1.0 -> 0.5 -> 0.0
        let mut day = NaiveDate::from_ymd_opt(2024, 1, 2).expect("valid start");
        let mut bars = Vec::with_capacity(40);
        let mut price = 100.0;
        for i in 0..40 {
            if i < 20 {
                price *= if i % 2 == 0 { 1.02 } else { 1.01 };
            } else {
                price *= if i % 2 == 0 { 0.95 } else { 0.97 };
            }
            bars.push(DailyBar {
                date: day.format("%Y-%m-%d").to_string(),
                close: price,
                adj_close: price,
            });
            day = day.succ_opt().expect("next day");
            while matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
                day = day.succ_opt().expect("next weekday");
            }
        }
        let start_date = bars[12].date.clone();
        let end_date = bars.last().expect("last bar").date.clone();
        let mut bars_by_ticker = HashMap::new();
        bars_by_ticker.insert("AAA".to_string(), bars);
        let md = MarketData::from_bars(bars_by_ticker);

        // 1. TrendFollowing + VolatilityTargeting portfolio emits telemetry spanning start..=end
        let trend_req = BacktestRequest {
            portfolio: Portfolio {
                name: "Trend+VT".to_string(),
                slices: vec![PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "AAA".to_string(),
                    },
                    weight: 100.0,
                }],
                strategies: vec![
                    Strategy::TrendFollowing {
                        name: "Trend 3/8d Daily".to_string(),
                        fast_lookback_days: 3,
                        slow_lookback_days: 8,
                        check_frequency: TrendRebalanceFreq::Daily,
                        cash_ticker: None,
                    },
                    Strategy::VolatilityTargeting {
                        name: "Vol Target 40% 5d Daily".to_string(),
                        target_vol_pct: 40.0,
                        vol_lookback_days: 5,
                        target_mode: crate::strategy::VolTargetMode::BreadthScaled,
                        check_frequency: TrendRebalanceFreq::Daily,
                    },
                    Strategy::Leverage {
                        name: "Max Leverage 2x".to_string(),
                        mode: crate::strategy::LeverageMode::MaxLeverage { max_leverage: 2.0 },
                        borrow_rate: crate::strategy::BorrowRate::default(),
                    },
                ],
            },
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: Some(start_date.clone()),
            end_date: Some(end_date.clone()),
        };
        let trend_spec = validate_portfolio_request(&trend_req).expect("valid trend+vt spec");
        let resp = run_portfolio_backtest(
            &trend_req,
            trend_spec,
            RiskFreeSchedule::from_rate(RiskFreeRate::Fixed { rate_pct: 0.0 }, None),
            &md,
        )
        .expect("trend+vt backtest");
        let telem = &resp.portfolio.strategy_telemetry;
        assert!(
            !telem.is_empty(),
            "expected strategy_telemetry to be populated"
        );
        assert_eq!(telem.first().expect("first").date, start_date);
        assert_eq!(telem.last().expect("last").date, end_date);
        // Must capture full (1.0), half (0.5), and cash (0.0) trend exposures as well as levered exposure (>100%)
        assert!(
            telem.iter().any(|p| (p.trend_exposure - 1.0).abs() < 1e-6),
            "expected full (1.0) trend exposure in telemetry"
        );
        assert!(
            telem.iter().any(|p| (p.trend_exposure - 0.5).abs() < 1e-6),
            "expected half (0.5) trend exposure in telemetry"
        );
        assert!(
            telem.iter().any(|p| p.trend_exposure < 1e-6),
            "expected cash (0.0) trend exposure in telemetry"
        );
        assert!(
            telem.iter().any(|p| p.gross_exposure_pct > 105.0),
            "expected >100% levered gross exposure in telemetry"
        );
        assert!(
            telem
                .iter()
                .all(|p| p.ticker_trend_exposure.contains_key("AAA")),
            "expected per-ticker trend exposure for AAA"
        );

        // 2. Drift-band-only portfolio omits strategy_telemetry (zero overhead)
        let drift_req = BacktestRequest {
            portfolio: Portfolio {
                name: "Drift Only".to_string(),
                slices: vec![PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "AAA".to_string(),
                    },
                    weight: 100.0,
                }],
                strategies: vec![Strategy::DriftBandRebalance {
                    name: "Drift Band ±3%".to_string(),
                    threshold_pct: 3.0,
                }],
            },
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: Some(start_date),
            end_date: Some(end_date),
        };
        let drift_spec = validate_portfolio_request(&drift_req).expect("valid drift spec");
        let drift_resp = run_portfolio_backtest(
            &drift_req,
            drift_spec,
            RiskFreeSchedule::from_rate(RiskFreeRate::Fixed { rate_pct: 0.0 }, None),
            &md,
        )
        .expect("drift backtest");
        assert!(drift_resp.portfolio.strategy_telemetry.is_empty());
    }

    #[test]
    fn compact_strategy_telemetry_enforces_hard_cap_even_with_daily_trend_flips() {
        let points: Vec<StrategyTelemetryPoint> = (0..2500)
            .map(|i| StrategyTelemetryPoint {
                date: format!("2020-{:02}-{:02}", (i / 28) % 12 + 1, (i % 28) + 1),
                gross_exposure_pct: if i % 2 == 0 { 100.0 } else { 0.0 },
                trend_exposure: if i % 2 == 0 { 1.0 } else { 0.0 },
                ticker_trend_exposure: BTreeMap::from([(
                    "AAA".to_string(),
                    if i % 2 == 0 { 1.0 } else { 0.0 },
                )]),
                weights: BTreeMap::from([("AAA".to_string(), 100.0)]),
            })
            .collect();

        let first_date = points.first().expect("first").date.clone();
        let last_date = points.last().expect("last").date.clone();
        let compacted = compact_strategy_telemetry(points, MAX_TELEMETRY_POINTS);
        assert!(compacted.len() <= MAX_TELEMETRY_POINTS);
        assert_eq!(compacted.first().expect("first").date, first_date);
        assert_eq!(compacted.last().expect("last").date, last_date);
    }

    #[test]
    fn compute_metrics_handles_zero_equity_wipeout_and_short_window_without_nan_or_inf() {
        // 1. Margin wipeout: value drops to 0.0 and stays at 0.0 (previously 0.0 / 0.0 = NaN)
        let dates = vec![
            "2024-01-02".to_string(),
            "2024-01-03".to_string(),
            "2024-01-04".to_string(),
        ];
        let values = vec![10_000.0, 0.0, 0.0];
        let rf = vec![0.0, 0.0, 0.0];
        let wiped = compute_metrics_with_rf(&dates, &values, &rf).expect("finite wiped metrics");
        assert!(wiped.metrics.cagr.is_finite());
        assert!(wiped.metrics.annualized_volatility.is_finite());
        assert!(wiped.metrics.sharpe_ratio.is_finite());

        // 2. Short 2-day window with extreme jump (previously (10.0).powf(365.25) = +inf)
        let short_dates = vec!["2024-01-02".to_string(), "2024-01-03".to_string()];
        let jump_vals = vec![10_000.0, 100_000.0];
        let jumped = compute_metrics_with_rf(&short_dates, &jump_vals, &[0.0, 0.0])
            .expect("finite jump metrics");
        assert!(jumped.metrics.cagr.is_finite());
        assert!(jumped.metrics.sharpe_ratio.is_finite());
    }
}
