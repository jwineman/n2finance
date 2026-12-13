//! Pure performance metrics (CAGR, volatility, time-varying excess-return Sharpe, drawdowns,
//! annualized dividend yield, and safeguarded Newton-Raphson XIRR).

use super::{
    MIN_DAILY_DIVIDEND_YIELD, TRADING_DAYS_PER_YEAR, XIRR_BRACKET_EPSILON, XIRR_RELATIVE_TOLERANCE,
    parse_iso_date,
};
use crate::error::BacktestError;
use crate::models::{DailyBar, PerformanceMetrics};
use crate::portfolio::{DOLLAR_EPSILON, ZERO_DENOMINATOR_EPSILON};
use chrono::NaiveDate;
use std::collections::HashMap;

/// Named output of [`compute_metrics_with_rf`], pairing summary statistics with the daily drawdown series.
#[derive(Debug, Clone)]
#[must_use]
pub struct MetricsOutput {
    pub metrics: PerformanceMetrics,
    pub drawdowns: Vec<f64>,
}

/// Derives sparse daily ex-dividend yields (`date -> fractional yield`) from split-adjusted
/// `close` and split+dividend-adjusted `adj_close`.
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

    let d0 = parse_iso_date(start_date, "start_date")?;
    let d_end = parse_iso_date(end_date, "end_date")?;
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

    let (drawdowns, max_dd, max_dd_peak_date, max_dd_trough_date) =
        compute_drawdown_series(dates, values);

    Ok(MetricsOutput {
        metrics: PerformanceMetrics {
            cagr,
            annualized_volatility,
            dividend_yield: 0.0,
            max_drawdown: max_dd,
            max_drawdown_peak_date: max_dd_peak_date,
            max_drawdown_trough_date: max_dd_trough_date,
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
pub(super) fn compute_drawdown_series(
    dates: &[String],
    values: &[f64],
) -> (Vec<f64>, f64, String, String) {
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
/// ending at `ending_value` on `end_date`.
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

/// Computes the XIRR-adjusted money-weighted Sharpe ratio anchored to TWR Sharpe.
#[must_use]
pub(super) fn compute_xirr_adjusted_sharpe(twr: &PerformanceMetrics, xirr: f64) -> f64 {
    if twr.annualized_volatility > ZERO_DENOMINATOR_EPSILON
        && xirr.is_finite()
        && twr.cagr.is_finite()
    {
        twr.sharpe_ratio + (xirr - twr.cagr) / twr.annualized_volatility
    } else {
        twr.sharpe_ratio
    }
}
