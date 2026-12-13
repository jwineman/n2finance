//! Declarative risk-free rate schedules (`Constant` vs historical `^IRX` 13-week T-bill yield).

use crate::models::{DailyBar, RiskFreeRate};

/// Yahoo Finance symbol for the 13-week U.S. Treasury bill annualized yield (%).
pub const RISK_FREE_RATE_TICKER: &str = "^IRX";

/// Fallback annualized risk-free rate (%) used only when historical `^IRX` data is unavailable.
pub const DEFAULT_FALLBACK_RF_PCT: f64 = 4.36;

/// Resolved risk-free rate schedule passed explicitly into backtest and benchmark runs.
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
    pub(super) const fn fallback_pct(&self) -> f64 {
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
                    raw.clamp(0.0, 50.0)
                } else {
                    fallback_pct.clamp(0.0, 50.0)
                }
            }
        }
    }

    #[must_use]
    pub fn daily_rates_for_dates(&self, dates: &[String]) -> Vec<f64> {
        dates.iter().map(|d| self.rate_pct_for_date(d)).collect()
    }
}
