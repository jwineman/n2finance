//! Shared request, response, and market-data DTOs serialized across the
//! Cloudflare Worker and React frontend.

use crate::backtest::RISK_FREE_RATE_TICKER;
use crate::benchmarks::all_benchmark_tickers;
use crate::market_data::PriceFeedRule;
use crate::portfolio::{Portfolio, RebalanceTrigger, Trade};
use crate::strategy::StrategyKind;
use crate::tax::{DailyRealizedGains, TaxDragSummary, TaxLotRealization};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct AllocationInput {
    pub ticker: String,
    pub weight: f64,
}

fn default_initial_capital() -> f64 {
    10_000.0
}

/// How the risk-free rate is supplied for a backtest run.
///
/// Using a tagged enum instead of `(risk_free_rate_pct, use_historical_rf)` makes invalid states
/// unrepresentable: historical mode carries no ignored scalar field, and fixed mode always carries
/// its explicit annualized percentage.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RiskFreeRate {
    #[default]
    Historical,
    Fixed {
        rate_pct: f64,
    },
}

impl RiskFreeRate {
    #[must_use]
    pub const fn is_historical(self) -> bool {
        matches!(self, Self::Historical)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct BacktestRequest {
    pub portfolio: Portfolio,
    #[serde(default = "default_initial_capital")]
    pub initial_capital: f64,
    #[serde(default)]
    pub risk_free_rate: RiskFreeRate,
    #[serde(default = "default_true")]
    pub align_to_benchmarks: bool,
    #[serde(default = "default_true")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub include_benchmarks: bool,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, PriceFeedRule>>", optional)
    )]
    pub price_feeds: BTreeMap<String, PriceFeedRule>,
}

impl BacktestRequest {
    /// Collects the deduplicated market tickers required to execute this request against
    /// `validated_portfolio` (leaf tickers, optional built-in benchmarks, and `^IRX` when using
    /// historical risk-free rates).
    #[must_use]
    pub fn required_tickers(&self, validated_portfolio: &Portfolio) -> Vec<String> {
        let mut tickers = Vec::new();
        let mut seen = HashSet::new();

        for ticker in validated_portfolio.leaf_tickers() {
            if seen.insert(ticker.clone()) {
                tickers.push(ticker);
            }
        }
        if self.include_benchmarks {
            for bench in all_benchmark_tickers() {
                if seen.insert(bench.to_string()) {
                    tickers.push(bench.to_string());
                }
            }
        }
        if self.risk_free_rate.is_historical() && seen.insert(RISK_FREE_RATE_TICKER.to_string()) {
            tickers.push(RISK_FREE_RATE_TICKER.to_string());
        }
        tickers
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct PerformanceMetrics {
    pub cagr: f64,
    pub annualized_volatility: f64,
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<f64>", optional))]
    pub dividend_yield: f64,
    pub max_drawdown: f64,
    pub max_drawdown_peak_date: String,
    pub max_drawdown_trough_date: String,
    pub sharpe_ratio: f64,
    pub total_return: f64,
    pub final_value: f64,
    pub best_day: f64,
    pub worst_day: f64,
}

/// Provenance of market data loaded for a ticker (`cache` vs `upstream` fetch).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DataOrigin {
    Cache,
    Upstream,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct RebalanceEvent {
    pub date: String,
    pub portfolio_value: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<RebalanceTrigger>>", optional)
    )]
    pub triggers: Vec<RebalanceTrigger>,
    pub weights_before: BTreeMap<String, f64>,
    pub weights_after: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<Trade>>", optional))]
    pub trades: Vec<Trade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub realized_gains: Option<TaxLotRealization>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct TickerCoverage {
    pub ticker: String,
    pub proxy_ticker: Option<String>,
    pub name: Option<String>,
    pub first_date: String,
    pub last_date: String,
    pub total_rows: usize,
    pub origin: DataOrigin,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct BenchmarkResult {
    pub ticker: String,
    pub label: String,
    pub description: String,
    pub start_date: String,
    pub end_date: String,
    pub same_window: bool,
    pub expense_ratio_pct: Option<f64>,
    pub metrics: PerformanceMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<AllocationInput>>", optional)
    )]
    pub allocations: Vec<AllocationInput>,
}

/// Compact snapshot of continuous strategy state (leverage, trend exposure, and weights)
/// for rich chart visualization without truncating at [`crate::backtest::MAX_REBALANCE_EVENTS`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct StrategyTelemetryPoint {
    pub date: String,
    /// Total invested market value as a percentage of portfolio equity (e.g., `100.0` = 1x, `150.0` = 1.5x margin, `0.0` = all cash).
    pub gross_exposure_pct: f64,
    /// Weighted portfolio-wide trend exposure scale (`0.0` = cash, `0.5` = half, `1.0` = full).
    pub trend_exposure: f64,
    /// Per-ticker trend exposure scale (`0.0`, `0.5`, or `1.0`) for exact per-asset MA crossover shading.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub ticker_trend_exposure: BTreeMap<String, f64>,
    /// Rolled-up percentage weights per leaf ticker (plus `"CASH"` when non-negligible), rounded to 1 decimal place.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub weights: BTreeMap<String, f64>,
}

/// Structured pairing of a portfolio strategy's display name and [`StrategyKind`] tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct StrategyMeta {
    pub name: String,
    pub kind: StrategyKind,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct PortfolioResult {
    pub label: String,
    pub allocations: Vec<AllocationInput>,
    pub rebalance_count: usize,
    pub rebalance_events: Vec<RebalanceEvent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<DailyRealizedGains>>", optional)
    )]
    pub realized_gains: Vec<DailyRealizedGains>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub tax_drag_summary: Option<TaxDragSummary>,
    pub expense_ratio_pct: Option<f64>,
    pub metrics: PerformanceMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<String>>", optional))]
    pub strategies: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<Vec<StrategyMeta>>", optional))]
    pub strategy_metadata: Vec<StrategyMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<StrategyTelemetryPoint>>", optional)
    )]
    pub strategy_telemetry: Vec<StrategyTelemetryPoint>,
}

/// Summary of scheduled DCA cashflows and ending dollar wealth vs benchmarks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct DcaSummary {
    pub total_contributed: f64,
    pub total_withdrawn: f64,
    pub net_invested: f64,
    pub ending_value: f64,
    pub dollar_gain: f64,
    pub benchmark_ending_values: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub money_weighted_metrics: Option<PerformanceMetrics>,
}

const fn is_false(value: &bool) -> bool {
    !*value
}

/// One daily portfolio observation emitted by `POST /api/backtest`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct BacktestPoint {
    pub date: String,
    pub value: f64,
    pub dd: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "ts-export", ts(as = "Option<bool>", optional))]
    pub rebalanced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub rf_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub div_yield: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dca_value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dca_dd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub net_invested: Option<f64>,
}

/// One daily benchmark observation emitted by `GET /api/benchmarks` (and optional
/// `BacktestResponse.benchmark_series`).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct BenchmarkPoint {
    pub date: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub benchmarks: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub benchmark_dds: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub benchmarks_dca: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub rf_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<BTreeMap<String, f64>>", optional)
    )]
    pub benchmark_divs: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
pub struct BacktestResponse {
    pub start_date: String,
    pub end_date: String,
    pub trading_days: usize,
    pub years: f64,
    pub initial_capital: f64,
    pub risk_free_rate: RiskFreeRate,
    pub risk_free_rate_pct: f64,
    pub limiting_ticker: String,
    pub ticker_coverage: Vec<TickerCoverage>,
    pub portfolio: PortfolioResult,
    pub benchmarks: Vec<BenchmarkResult>,
    pub series: Vec<BacktestPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        feature = "ts-export",
        ts(as = "Option<Vec<BenchmarkPoint>>", optional)
    )]
    pub benchmark_series: Vec<BenchmarkPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub dca_summary: Option<DcaSummary>,
}

/// Stored metadata for a ticker's daily bar series in [`crate::market_data::DataStore`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TickerMetadata {
    pub symbol: String,
    pub name: Option<String>,
    pub currency: Option<String>,
    pub first_date: Option<String>,
    pub last_date: Option<String>,
    pub row_count: usize,
    pub last_synced_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coingecko_id: Option<String>,
}

impl TickerMetadata {
    /// Builds consistent metadata from a ticker symbol, optional labels, and its daily bars.
    #[must_use]
    pub fn from_bars(
        symbol: impl Into<String>,
        name: Option<String>,
        currency: Option<String>,
        bars: &[DailyBar],
        synced_at: i64,
    ) -> Self {
        Self {
            symbol: symbol.into(),
            name,
            currency,
            first_date: bars.first().map(|b| b.date.clone()),
            last_date: bars.last().map(|b| b.date.clone()),
            row_count: bars.len(),
            last_synced_at: synced_at,
            coingecko_id: None,
        }
    }

    /// Attaches an optional CoinGecko coin ID (used by on-chain feeds for separated DefiLlama backfills).
    #[must_use]
    pub fn with_coingecko_id(mut self, coingecko_id: Option<String>) -> Self {
        self.coingecko_id = coingecko_id;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyBar {
    pub date: String,
    pub close: f64,
    pub adj_close: f64,
}

/// Sparse cash dividend event reported by upstream market data (`events=div`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DividendEvent {
    pub date: String,
    pub amount: f64,
}

/// Sparse stock split event reported by upstream market data (`events=split`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitEvent {
    pub date: String,
    pub numerator: f64,
    pub denominator: f64,
}

/// Immutable daily price series paired with its [`TickerMetadata`] and sparse corporate actions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceSeries {
    pub bars: Vec<DailyBar>,
    pub metadata: TickerMetadata,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dividends: Vec<DividendEvent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splits: Vec<SplitEvent>,
}

impl PriceSeries {
    /// Constructs a [`PriceSeries`] with derived date bounds and row count.
    #[must_use]
    pub fn new(
        symbol: impl Into<String>,
        name: Option<String>,
        currency: Option<String>,
        bars: Vec<DailyBar>,
        synced_at: i64,
    ) -> Self {
        Self::with_events(
            symbol,
            name,
            currency,
            bars,
            Vec::new(),
            Vec::new(),
            synced_at,
        )
    }

    /// Constructs a [`PriceSeries`] with explicit sparse dividend and split events.
    #[must_use]
    pub fn with_events(
        symbol: impl Into<String>,
        name: Option<String>,
        currency: Option<String>,
        bars: Vec<DailyBar>,
        dividends: Vec<DividendEvent>,
        splits: Vec<SplitEvent>,
        synced_at: i64,
    ) -> Self {
        let metadata = TickerMetadata::from_bars(symbol, name, currency, &bars, synced_at);
        Self {
            bars,
            metadata,
            dividends,
            splits,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

/// Evaluation cadence for trend-following, risk-parity, and volatility-targeting strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TrendRebalanceFreq {
    Daily,
    Weekly,
    Monthly,
}
