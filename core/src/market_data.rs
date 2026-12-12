//! Hexagonal market-data ports ([`PriceApi`], [`DataStore`]), declarative [`PriceSource`] rules,
//! and immutable [`MarketData`] constructors for cache-miss loading and ETF/index stitching.

use crate::backtest::{RISK_FREE_RATE_TICKER, RiskFreeSchedule, run_portfolio_backtest};
use crate::error::MarketDataError;
pub use crate::models::DataOrigin;
use crate::models::{
    BacktestRequest, DailyBar, PriceSeries, RiskFreeRate, TickerCoverage, TickerMetadata,
};
use crate::onchain::parse_canonical_onchain;
use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use crate::strategy::{BorrowRate, LeverageCheckFreq, LeverageMode, Strategy};
use crate::yahoo_parse::normalize_ticker;
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Weekday};
use futures_util::future::join_all;
use std::collections::{HashMap, HashSet};
use std::future::Future;

/// Date boundary at which a pre-inception [`Backfill`] splices into its live series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpliceBoundary {
    /// Automatically splice strictly prior to the live series' first trading date.
    LiveInception,
    /// Splice strictly prior to an explicit `YYYY-MM-DD` cutoff date.
    BeforeDate(&'static str),
}

fn stacked_two_slice_portfolio(
    name: &str,
    leg_a: &str,
    leg_b: &str,
    target_leverage: f64,
    spread_pct: f64,
) -> Portfolio {
    Portfolio {
        name: name.to_string(),
        slices: vec![
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: leg_a.to_string(),
                },
                weight: 50.0,
            },
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: leg_b.to_string(),
                },
                weight: 50.0,
            },
        ],
        strategies: vec![
            Strategy::Leverage {
                name: format!("Fixed Leverage {target_leverage}x Monthly (^IRX + {spread_pct}%)"),
                mode: LeverageMode::FixedRatio {
                    target_leverage,
                    check_frequency: LeverageCheckFreq::Monthly,
                },
                borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct },
            },
            Strategy::DriftBandRebalance {
                name: "Drift Band ±5%".to_string(),
                threshold_pct: 5.0,
            },
        ],
    }
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates WisdomTree's `GDE`
/// (`50% SPY / 50% GLD` + `Fixed Leverage 1.8x Monthly (^IRX + 0.25%)` + `Drift Band ±5%`
/// = 90% S&P 500 + 90% Gold financed at `^IRX` + `0.80 × 25 bps = 20 bps/yr` ER drag).
#[must_use]
pub fn gde_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("90% SPY + 90% GLD", "SPY", "GLD", 1.8, 0.25)
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates Return Stacked's `RSBT`
/// (`50% BND / 50% DBMF` + `Fixed Leverage 2x Monthly (^IRX + 0.15%)` + `Drift Band ±5%`
/// = 100% US Aggregate Bonds + 100% Managed Futures back to 2008 via `DBMF -> IDX-SGCTA`).
#[must_use]
pub fn rsbt_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("100% BND + 100% DBMF", "BND", "DBMF", 2.0, 0.15)
}

/// Builds the 2-slice leveraged [`Portfolio`] that replicates Return Stacked's `RSST`
/// (`50% SPY / 50% DBMF` + `Fixed Leverage 2x Monthly (^IRX + 0.15%)` + `Drift Band ±5%`
/// = 100% S&P 500 + 100% Managed Futures back to 2008 via `DBMF -> IDX-SGCTA`).
#[must_use]
pub fn rsst_backfill_portfolio() -> Portfolio {
    stacked_two_slice_portfolio("100% SPY + 100% DBMF", "SPY", "DBMF", 2.0, 0.15)
}

/// Source of pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq)]
pub enum BackfillSource {
    /// Store-only historical index CSV (`bars:IDX-*`).
    StoredIndex(&'static str),
    /// Pure-Rust [`Portfolio`] simulated through [`run_portfolio_backtest`].
    Portfolio(Box<Portfolio>),
}

/// Pre-inception history stitched onto the front of a live [`PriceSource`].
#[derive(Debug, Clone, PartialEq)]
pub struct Backfill {
    pub source: BackfillSource,
    pub label: &'static str,
    pub fee_drag_bps: f64,
    pub boundary: SpliceBoundary,
}

impl Backfill {
    /// Lookup key for this backfill's bar series in the materialized backfill map.
    #[must_use]
    pub const fn lookup_key(&self) -> &'static str {
        match self.source {
            BackfillSource::StoredIndex(sym) => sym,
            BackfillSource::Portfolio(_) => self.label,
        }
    }
}

/// Declarative specification describing how a logical ticker resolves its [`PriceSeries`].
#[derive(Debug, Clone, PartialEq)]
pub enum PriceSource<'a> {
    /// Use the ticker's own market feed, optionally stitched with a pre-inception [`Backfill`].
    Live {
        symbol: &'a str,
        backfill: Option<Backfill>,
    },
    /// Substitute a longer-running market feed for the ticker's entire history (e.g., `GLDM -> GLD`).
    Proxy {
        source_symbol: &'static str,
        label: &'static str,
    },
}

impl<'a> PriceSource<'a> {
    /// Resolves a logical ticker symbol into its declarative [`PriceSource`].
    #[must_use]
    pub fn resolve(symbol: &'a str) -> Self {
        match symbol {
            // Full-history proxy swaps
            "GLDM" => Self::proxy("GLD"),
            "IBIT" => Self::proxy("BTC-USD"),
            "ETHB" => Self::proxy("ETH-USD"),

            // Pre-inception index stitches (live ETF + store-only historical index CSV)
            // SG CTA Index and MARNX NAV are already published net of fund fees (0 bps drag).
            "DBMF" => Self::live("DBMF").backfill_index("IDX-SGCTA", "SG CTA", 0.0),
            "CLSE" => Self::live("CLSE").backfill_index("IDX-MARNX", "MARNX", 0.0),
            "AVUV" => {
                Self::live("AVUV").backfill_index("IDX-KF-USSV", "Ken French US Small Value", 25.0)
            }
            "AVDV" => Self::live("AVDV").backfill_index(
                "IDX-KF-INTLSV",
                "Ken French Intl Small Value",
                36.0,
            ),
            "SPMO" => {
                Self::live("SPMO").backfill_index("IDX-KF-USMOM", "Ken French US Momentum", 13.0)
            }

            // Pre-inception portfolio stitches (simulated via the core backtest engine;
            // fund expense ratios are already modeled via borrow spread, so extra drag is 0).
            "GDE" => Self::live("GDE").backfill_portfolio(
                gde_backfill_portfolio(),
                "90% SPY + 90% GLD",
                0.0,
            ),
            "RSBT" => Self::live("RSBT").backfill_portfolio(
                rsbt_backfill_portfolio(),
                "100% BND + 100% DBMF",
                0.0,
            ),
            "RSST" => Self::live("RSST").backfill_portfolio(
                rsst_backfill_portfolio(),
                "100% SPY + 100% DBMF",
                0.0,
            ),

            _ => Self::live(symbol),
        }
    }

    /// Creates a direct live market feed for `symbol`.
    #[must_use]
    pub const fn live(symbol: &'a str) -> Self {
        Self::Live {
            symbol,
            backfill: None,
        }
    }

    /// Creates a full-history proxy substituting `source_symbol` for the logical ticker.
    #[must_use]
    pub const fn proxy(source_symbol: &'static str) -> Self {
        Self::Proxy {
            source_symbol,
            label: source_symbol,
        }
    }

    /// Attaches a store-only historical index CSV (`bars:IDX-*`) stitched prior to live inception.
    #[must_use]
    pub fn backfill_index(
        self,
        index_symbol: &'static str,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::StoredIndex(index_symbol),
                    label,
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Attaches a [`Portfolio`] backfill simulated via [`run_portfolio_backtest`] and stitched
    /// prior to live inception.
    #[must_use]
    pub fn backfill_portfolio(
        self,
        portfolio: Portfolio,
        label: &'static str,
        fee_drag_bps: f64,
    ) -> Self {
        match self {
            Self::Live { symbol, .. } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    source: BackfillSource::Portfolio(Box::new(portfolio)),
                    label,
                    fee_drag_bps,
                    boundary: SpliceBoundary::LiveInception,
                }),
            },
            proxy @ Self::Proxy { .. } => proxy,
        }
    }

    /// Overrides the splice boundary of an attached [`Backfill`] to an explicit `YYYY-MM-DD` cutoff.
    #[must_use]
    pub fn before(self, cutoff_date: &'static str) -> Self {
        match self {
            Self::Live {
                symbol,
                backfill: Some(backfill),
            } => Self::Live {
                symbol,
                backfill: Some(Backfill {
                    boundary: SpliceBoundary::BeforeDate(cutoff_date),
                    ..backfill
                }),
            },
            other => other,
        }
    }

    /// Primary market symbol loaded via [`DataStore`] / [`PriceApi`].
    #[must_use]
    pub const fn primary_symbol(&self) -> &'a str {
        match *self {
            Self::Live { symbol, .. } => symbol,
            Self::Proxy { source_symbol, .. } => source_symbol,
        }
    }

    /// Optional store-only index symbol referenced by this source's [`Backfill`].
    #[must_use]
    pub const fn stored_index_symbol(&self) -> Option<&'static str> {
        match self {
            Self::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::StoredIndex(index_symbol),
                        ..
                    }),
                ..
            } => Some(*index_symbol),
            _ => None,
        }
    }

    /// Materializes this [`PriceSource`] against loaded primary and backfill bars into
    /// final daily bars and [`TickerCoverage`] metadata.
    #[must_use]
    pub fn materialize(
        &self,
        logical_ticker: &str,
        primary: PriceSeries,
        origin: DataOrigin,
        backfills: &HashMap<&'static str, Vec<DailyBar>>,
    ) -> (Vec<DailyBar>, TickerCoverage) {
        let (bars, proxy_label) = match self {
            Self::Proxy { label, .. } => (primary.bars, Some((*label).to_string())),
            Self::Live {
                backfill: Some(backfill),
                ..
            } => {
                match backfills.get(backfill.lookup_key()).and_then(|bf_bars| {
                    stitch_pre_inception_bars(
                        &primary.bars,
                        bf_bars,
                        backfill.fee_drag_bps,
                        backfill.boundary,
                    )
                }) {
                    Some((stitched, splice_date)) => (
                        stitched,
                        Some(format!("{} pre-{splice_date}", backfill.label)),
                    ),
                    None => (primary.bars, None),
                }
            }
            Self::Live { backfill: None, .. } => (primary.bars, None),
        };

        Self::finish_materialized(logical_ticker, bars, primary.metadata, origin, proxy_label)
    }

    fn finish_materialized(
        logical_ticker: &str,
        bars: Vec<DailyBar>,
        metadata: TickerMetadata,
        origin: DataOrigin,
        proxy_ticker: Option<String>,
    ) -> (Vec<DailyBar>, TickerCoverage) {
        let first_date = bars
            .first()
            .map(|b| b.date.clone())
            .unwrap_or_else(|| metadata.first_date.unwrap_or_default());
        let last_date = bars
            .last()
            .map(|b| b.date.clone())
            .unwrap_or_else(|| metadata.last_date.unwrap_or_default());
        let coverage = TickerCoverage {
            ticker: logical_ticker.to_string(),
            proxy_ticker,
            name: metadata.name,
            first_date,
            last_date,
            total_rows: bars.len(),
            origin,
        };
        (bars, coverage)
    }
}

/// Immutable historical market data keyed by logical portfolio/benchmark ticker.
#[derive(Debug, Clone, Default)]
pub struct MarketData {
    pub bars_by_ticker: HashMap<String, Vec<DailyBar>>,
    pub coverage_by_ticker: HashMap<String, TickerCoverage>,
}

impl MarketData {
    /// Constructs [`MarketData`] from raw bars with empty coverage metadata (convenient in tests).
    #[must_use]
    pub fn from_bars(bars_by_ticker: HashMap<String, Vec<DailyBar>>) -> Self {
        Self {
            bars_by_ticker,
            coverage_by_ticker: HashMap::new(),
        }
    }

    /// Returns the daily price bars for `ticker`, if present.
    #[must_use]
    pub fn bars(&self, ticker: &str) -> Option<&[DailyBar]> {
        self.bars_by_ticker.get(ticker).map(Vec::as_slice)
    }

    /// Returns the [`TickerCoverage`] record for `ticker`, if present.
    #[must_use]
    pub fn coverage(&self, ticker: &str) -> Option<&TickerCoverage> {
        self.coverage_by_ticker.get(ticker)
    }
}

/// Maximum number of concurrent upstream [`PriceApi`] fetches per [`MarketData::load`] batch.
///
/// Bounding concurrency and processing misses in fail-fast chunks prevents a single request with
/// an invalid ticker from fanning out and persisting dozens of sibling tickers in parallel.
pub const MAX_CONCURRENT_UPSTREAM_FETCHES: usize = 4;
/// Maximum number of cold (uncached) ticker fetches allowed in a single request so one request
/// cannot blow edge subrequest limits or abuse upstream APIs.
pub const MAX_UNCACHED_FETCHES_PER_REQUEST: usize = 8;
/// Stricter cold-fetch cap for on-chain DEX assets, each of which can take up to 11 subrequests
/// (staying safely under Cloudflare Workers Free's 50-subrequest-per-invocation ceiling).
pub const MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST: usize = 3;
/// Minimum elapsed seconds between tail-refresh attempts for the same symbol (prevents repeated
/// upstream fetches on US market holidays when no newer daily bar exists yet).
pub const MIN_REFRESH_COOLDOWN_SECS: i64 = 6 * 60 * 60; // 6 hours
/// Overlap window (in calendar days) fetched before `cached.last_date` so tail refresh can verify
/// split invariance and anchor `adj_close` chaining across ex-dividend dates.
const TAIL_OVERLAP_DAYS: i64 = 7;
/// Relative tolerance on overlapping `close` prices before assuming a retroactive stock split.
const SPLIT_OVERLAP_REL_TOLERANCE: f64 = 0.005;

/// Controls whether [`MarketData::load_with_policy`] refreshes stale cached entries incrementally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessPolicy {
    /// Serve cached entries without checking staleness or making upstream tail-refresh calls
    /// (ideal for offline CLI runs or deterministic replay).
    CacheOnly,
    /// When a cached entry is older than the latest completed market session (past cooldown),
    /// fetch only the missing tail via [`PriceApi::fetch_range`] and append new bars.
    AppendIfStale,
}

/// Port for fetching historical daily price series from an upstream market-data provider.
pub trait PriceApi {
    /// Fetches full daily closing history for normalized `symbol` through `now_unix_secs`.
    fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> impl Future<Output = Result<PriceSeries, MarketDataError>>;

    /// Fetches daily bars starting from `period1_unix_secs` through `now_unix_secs` for
    /// incremental tail refreshes. Defaults to [`Self::fetch_full_history`] for simple doubles.
    fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> impl Future<Output = Result<PriceSeries, MarketDataError>> {
        let _ = period1_unix_secs;
        self.fetch_full_history(symbol, now_unix_secs)
    }
}

/// Returns the latest expected completed daily bar date (`YYYY-MM-DD`) at `now_unix_secs`.
///
/// 24/7 crypto (`*-USD`, on-chain `{network}:{address}`) expects yesterday UTC; traditional
/// US/global markets expect the latest completed weekday (counting today after 22:00 UTC,
/// allowing ~1h after the 16:00 ET US close).
#[must_use]
pub fn expected_latest_session_date(symbol: &str, now_unix_secs: i64) -> Option<String> {
    let dt = DateTime::from_timestamp(now_unix_secs, 0)?;
    let today = dt.date_naive();
    let is_crypto_24_7 = symbol.ends_with("-USD")
        || symbol.ends_with("-usd")
        || parse_canonical_onchain(symbol).is_some();

    let expected = if is_crypto_24_7 {
        today - Duration::days(1)
    } else {
        match dt.weekday() {
            Weekday::Sat => today - Duration::days(1),
            Weekday::Sun => today - Duration::days(2),
            Weekday::Mon if dt.hour() < 22 => today - Duration::days(3),
            _ if dt.hour() < 22 => today - Duration::days(1),
            _ => today,
        }
    };
    Some(expected.format("%Y-%m-%d").to_string())
}

/// Returns `Some(overlap_period1_unix_secs)` if `series` should be incrementally tail-refreshed
/// at `now_unix_secs`, or `None` if it is already up to date, within cooldown, or a static index.
#[must_use]
pub fn tail_refresh_start_ts(series: &PriceSeries, now_unix_secs: i64) -> Option<i64> {
    let symbol = series.metadata.symbol.as_str();
    if symbol.starts_with("IDX-") || series.bars.is_empty() {
        return None;
    }
    if series.metadata.last_synced_at > 0
        && now_unix_secs.saturating_sub(series.metadata.last_synced_at) < MIN_REFRESH_COOLDOWN_SECS
    {
        return None;
    }
    let last_date_str = series
        .metadata
        .last_date
        .as_deref()
        .or_else(|| series.bars.last().map(|b| b.date.as_str()))?;
    let expected = expected_latest_session_date(symbol, now_unix_secs)?;
    if last_date_str >= expected.as_str() {
        return None;
    }
    let last_date = NaiveDate::parse_from_str(last_date_str, "%Y-%m-%d").ok()?;
    let overlap_date = last_date - Duration::days(TAIL_OVERLAP_DAYS);
    let overlap_ts = overlap_date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
    Some(overlap_ts.max(0))
}

/// Outcome of attempting to splice a tail fetch onto an existing cached [`PriceSeries`].
#[derive(Debug)]
pub enum TailMergeOutcome {
    /// Tail fetch contained no bars strictly newer than the cached series (e.g. market holiday).
    UpToDate,
    /// Tail bars were appended cleanly without mutating any historical bar.
    Appended(PriceSeries),
    /// A retroactive stock split or price revision was detected on the overlap window; caller
    /// should fall back to [`PriceApi::fetch_full_history`].
    NeedsFullRefetch,
}

/// Pure, append-only splice of an incremental `tail` fetch onto a `cached` [`PriceSeries`].
///
/// Verifies split invariance across overlapping dates, chains `adj_close` multiplicatively at the
/// latest overlapping bar so ex-dividend adjustments remain exact without mutating earlier bars,
/// and triggers [`TailMergeOutcome::NeedsFullRefetch`] only when a stock split or overlap revision
/// is detected.
#[must_use]
pub fn merge_tail_bars(cached: &PriceSeries, tail: &PriceSeries) -> TailMergeOutcome {
    let Some(cached_last) = cached.bars.last() else {
        return TailMergeOutcome::NeedsFullRefetch;
    };
    let cached_last_date = cached_last.date.as_str();
    let symbol = cached.metadata.symbol.as_str();
    let is_yield_index = symbol.eq_ignore_ascii_case(RISK_FREE_RATE_TICKER);
    let is_onchain = parse_canonical_onchain(symbol).is_some();

    if tail
        .splits
        .iter()
        .any(|s| s.date.as_str() > cached_last_date)
    {
        return TailMergeOutcome::NeedsFullRefetch;
    }

    let cached_by_date: HashMap<&str, &DailyBar> =
        cached.bars.iter().map(|b| (b.date.as_str(), b)).collect();

    let mut latest_overlap: Option<(&DailyBar, &DailyBar)> = None;
    for tail_bar in &tail.bars {
        if let Some(&cached_bar) = cached_by_date.get(tail_bar.date.as_str()) {
            if !is_yield_index && !is_onchain && cached_bar.close > 0.0 {
                let rel_diff = (tail_bar.close - cached_bar.close).abs() / cached_bar.close;
                if rel_diff > SPLIT_OVERLAP_REL_TOLERANCE {
                    return TailMergeOutcome::NeedsFullRefetch;
                }
            }
            latest_overlap = Some((cached_bar, tail_bar));
        }
    }

    let newer_bars: Vec<&DailyBar> = tail
        .bars
        .iter()
        .filter(|b| b.date.as_str() > cached_last_date)
        .collect();
    if newer_bars.is_empty() {
        return TailMergeOutcome::UpToDate;
    }

    let adj_scale = if is_yield_index || is_onchain {
        1.0
    } else {
        let Some((cached_anchor, tail_anchor)) = latest_overlap else {
            return TailMergeOutcome::NeedsFullRefetch;
        };
        if cached_anchor.adj_close <= 0.0
            || tail_anchor.adj_close <= 0.0
            || !cached_anchor.adj_close.is_finite()
            || !tail_anchor.adj_close.is_finite()
        {
            return TailMergeOutcome::NeedsFullRefetch;
        }
        cached_anchor.adj_close / tail_anchor.adj_close
    };

    let mut merged_bars = Vec::with_capacity(cached.bars.len() + newer_bars.len());
    merged_bars.extend_from_slice(&cached.bars);
    for bar in newer_bars {
        merged_bars.push(DailyBar {
            date: bar.date.clone(),
            close: bar.close,
            adj_close: bar.adj_close * adj_scale,
        });
    }

    let mut merged_divs = cached.dividends.clone();
    merged_divs.extend(
        tail.dividends
            .iter()
            .filter(|d| d.date.as_str() > cached_last_date)
            .cloned(),
    );
    let mut merged_splits = cached.splits.clone();
    merged_splits.extend(
        tail.splits
            .iter()
            .filter(|s| s.date.as_str() > cached_last_date)
            .cloned(),
    );

    let name = cached
        .metadata
        .name
        .clone()
        .or_else(|| tail.metadata.name.clone());
    let currency = cached
        .metadata
        .currency
        .clone()
        .or_else(|| tail.metadata.currency.clone());

    TailMergeOutcome::Appended(PriceSeries::with_events(
        symbol,
        name,
        currency,
        merged_bars,
        merged_divs,
        merged_splits,
        cached.metadata.last_synced_at,
    ))
}

/// Port for persisting and reading ticker bar series.
pub trait DataStore {
    /// Reads stored bars and metadata for `symbol`, returning `Ok(None)` on a cache miss.
    fn ticker(
        &self,
        symbol: &str,
    ) -> impl Future<Output = Result<Option<PriceSeries>, MarketDataError>>;

    /// Persists `series` stamped at `synced_at`, returning the stored [`TickerMetadata`].
    fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> impl Future<Output = Result<TickerMetadata, MarketDataError>>;

    /// Returns `true` when `symbol` carries an active short-lived negative-cache entry.
    fn is_missing(&self, symbol: &str) -> impl Future<Output = Result<bool, MarketDataError>>;

    /// Persists a short-lived negative-cache entry for a missing or unusable `symbol`.
    fn mark_missing(
        &self,
        symbol: &str,
        synced_at: i64,
    ) -> impl Future<Output = Result<(), MarketDataError>>;
}

fn deduplicated_source_symbols(logical_tickers: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        let source = PriceSource::resolve(ticker);
        let primary = source.primary_symbol();
        if seen.insert(primary.to_string()) {
            out.push(primary.to_string());
        }
        if let PriceSource::Live {
            backfill:
                Some(Backfill {
                    source: BackfillSource::Portfolio(portfolio),
                    ..
                }),
            ..
        } = source
        {
            for leaf in portfolio.leaf_tickers() {
                let leaf_primary = PriceSource::resolve(&leaf).primary_symbol().to_string();
                if seen.insert(leaf_primary.clone()) {
                    out.push(leaf_primary);
                }
            }
            if seen.insert(RISK_FREE_RATE_TICKER.to_string()) {
                out.push(RISK_FREE_RATE_TICKER.to_string());
            }
        }
    }
    out
}

fn deduplicated_backfill_symbols(logical_tickers: &[String]) -> Vec<&'static str> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ticker in logical_tickers {
        let source = PriceSource::resolve(ticker);
        if let Some(sym) = source.stored_index_symbol()
            && seen.insert(sym)
        {
            out.push(sym);
        }
        if let PriceSource::Live {
            backfill:
                Some(Backfill {
                    source: BackfillSource::Portfolio(portfolio),
                    ..
                }),
            ..
        } = source
        {
            for leaf in portfolio.leaf_tickers() {
                if let Some(sym) = PriceSource::resolve(&leaf).stored_index_symbol()
                    && seen.insert(sym)
                {
                    out.push(sym);
                }
            }
        }
    }
    out
}

fn is_valid_price_bar(bar: &DailyBar) -> bool {
    bar.close.is_finite() && bar.adj_close.is_finite() && bar.close > 0.0 && bar.adj_close > 0.0
}

/// Stitches pre-inception historical index bars onto the front of `live_bars` at `boundary`.
///
/// Scales both `close` and `adj_close` to meet the first live bar at/after the splice boundary
/// continuously so `adj_close / close` stays continuous across the splice (preventing spurious
/// dividend jumps and preserving post-inception ETF dividends). Subtracts annualized `fee_drag_bps`
/// from gross index returns over the calendar span prior to the anchor date.
///
/// Returns `Some((stitched_bars, splice_date))` or `None` if no valid pre-splice bars exist.
#[must_use]
pub fn stitch_pre_inception_bars(
    live_bars: &[DailyBar],
    backfill_bars: &[DailyBar],
    fee_drag_bps: f64,
    boundary: SpliceBoundary,
) -> Option<(Vec<DailyBar>, String)> {
    let live_tail: &[DailyBar] = match boundary {
        SpliceBoundary::LiveInception => live_bars,
        SpliceBoundary::BeforeDate(cutoff) => {
            let start_idx = live_bars.partition_point(|b| b.date.as_str() < cutoff);
            &live_bars[start_idx..]
        }
    };
    let first_live = live_tail.first().filter(|b| is_valid_price_bar(b))?;
    let splice_date = first_live.date.as_str();

    let valid_pre: Vec<&DailyBar> = backfill_bars
        .iter()
        .filter(|b| b.date.as_str() < splice_date && is_valid_price_bar(b))
        .collect();
    let &last_pre = valid_pre.last()?;

    // Prefer an exact date-overlap anchor on `splice_date`; fall back to the latest bar before it.
    let anchor = backfill_bars
        .iter()
        .find(|b| b.date.as_str() == splice_date && is_valid_price_bar(b))
        .unwrap_or(last_pre);

    let anchor_date = NaiveDate::parse_from_str(&anchor.date, "%Y-%m-%d").ok();
    let base_close_scale = first_live.close / anchor.close;
    let base_adj_scale = first_live.adj_close / anchor.adj_close;
    let annual_fee = (fee_drag_bps / 10_000.0).clamp(0.0, 0.25);

    let stitched: Vec<DailyBar> = valid_pre
        .into_iter()
        .map(|bar| {
            let fee_multiplier = if annual_fee > 0.0
                && let (Some(a_dt), Ok(b_dt)) = (
                    anchor_date,
                    NaiveDate::parse_from_str(&bar.date, "%Y-%m-%d"),
                ) {
                let dt_years = ((a_dt - b_dt).num_days().max(0) as f64) / 365.25;
                (1.0 - annual_fee).powf(-dt_years)
            } else {
                1.0
            };
            DailyBar {
                date: bar.date.clone(),
                close: bar.close * base_close_scale * fee_multiplier,
                adj_close: bar.adj_close * base_adj_scale * fee_multiplier,
            }
        })
        .chain(live_tail.iter().cloned())
        .collect();

    Some((stitched, first_live.date.clone()))
}

async fn load_backfills_from_store<S: DataStore>(
    store: &S,
    logical_tickers: &[String],
) -> Result<HashMap<&'static str, Vec<DailyBar>>, MarketDataError> {
    let backfill_symbols = deduplicated_backfill_symbols(logical_tickers);
    if backfill_symbols.is_empty() {
        return Ok(HashMap::new());
    }
    let tasks = backfill_symbols.into_iter().map(|sym| async move {
        let res = store.ticker(sym).await;
        (sym, res)
    });
    let results = join_all(tasks).await;

    let mut by_source = HashMap::with_capacity(results.len());
    for (sym, res) in results {
        if let Some(entry) = res?
            && !entry.bars.is_empty()
        {
            by_source.insert(sym, entry.bars);
        }
    }
    Ok(by_source)
}

/// Simulates a [`Portfolio`] through [`run_portfolio_backtest`] up through `max_end_date`
/// (typically the live ETF's inception date) to produce pre-inception daily bars.
///
/// Resolves any direct proxy (`GLDM -> GLD`) or store-only index backfill (`DBMF -> IDX-SGCTA`)
/// on the portfolio's leaf tickers so chained backfills (like `RSBT -> BND + DBMF -> IDX-SGCTA`)
/// extend through the full index history without recursive portfolio simulation.
///
/// Returns `None` if any required underlying ticker is absent from `series_by_source` or the
/// simulation has insufficient overlapping history.
#[must_use]
pub fn synthesize_portfolio_bars(
    spec: Portfolio,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<&'static str, Vec<DailyBar>>,
    max_end_date: Option<&str>,
) -> Option<Vec<DailyBar>> {
    let leaf_tickers = spec.leaf_tickers();

    let mut sub_bars = HashMap::with_capacity(leaf_tickers.len());
    for ticker in &leaf_tickers {
        let leaf_source = PriceSource::resolve(ticker);
        let (series, _) = series_by_source.get(leaf_source.primary_symbol())?;

        // Materialize any store-only index backfill on this leaf (e.g., DBMF -> IDX-SGCTA)
        // before slicing through `max_end_date`.
        let maybe_stitched = match leaf_source {
            PriceSource::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::StoredIndex(idx_sym),
                        fee_drag_bps,
                        boundary,
                        ..
                    }),
                ..
            } => stored_backfills.get(idx_sym).and_then(|bf_bars| {
                stitch_pre_inception_bars(&series.bars, bf_bars, fee_drag_bps, boundary)
                    .map(|(stitched, _)| stitched)
            }),
            _ => None,
        };
        let full_bars = maybe_stitched.as_deref().unwrap_or(series.bars.as_slice());

        let slice = match max_end_date {
            Some(cutoff) => {
                let end = full_bars.partition_point(|b| b.date.as_str() <= cutoff);
                &full_bars[..end]
            }
            None => full_bars,
        };
        if slice.len() < 2 {
            return None;
        }
        sub_bars.insert(ticker.clone(), slice.to_vec());
    }

    let irx_bars = series_by_source
        .get(RISK_FREE_RATE_TICKER)
        .map(|(series, _)| series.bars.as_slice());
    let rf_schedule = RiskFreeSchedule::from_rate(RiskFreeRate::Historical, irx_bars);
    let sub_market_data = MarketData::from_bars(sub_bars);

    let req = BacktestRequest {
        portfolio: spec.clone(),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: max_end_date.map(str::to_string),
    };

    let resp = run_portfolio_backtest(&req, spec, rf_schedule, &sub_market_data).ok()?;
    if resp.series.len() < 2 {
        return None;
    }

    Some(
        resp.series
            .into_iter()
            .map(|pt| DailyBar {
                date: pt.date,
                close: pt.value,
                adj_close: pt.value,
            })
            .collect(),
    )
}

fn populate_synthetic_backfills(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &mut HashMap<&'static str, Vec<DailyBar>>,
) {
    let mut synthesized_entries: Vec<(&'static str, Vec<DailyBar>)> = Vec::new();
    let mut scheduled: HashSet<&'static str> = HashSet::new();

    for ticker in logical_tickers {
        let PriceSource::Live {
            symbol,
            backfill: Some(backfill),
        } = PriceSource::resolve(ticker)
        else {
            continue;
        };

        let key = backfill.lookup_key();
        let BackfillSource::Portfolio(portfolio) = backfill.source else {
            continue;
        };
        if backfills_by_source.contains_key(key) || !scheduled.insert(key) {
            continue;
        }

        // Only simulate through the splice date (live inception or explicit cutoff) to avoid
        // wasting CPU on post-inception days that `stitch_pre_inception_bars` discards.
        let splice_cutoff = match backfill.boundary {
            SpliceBoundary::BeforeDate(cutoff) => Some(cutoff),
            SpliceBoundary::LiveInception => series_by_source
                .get(symbol)
                .and_then(|(s, _)| s.bars.first())
                .map(|b| b.date.as_str()),
        };

        if let Some(synthesized) = synthesize_portfolio_bars(
            *portfolio,
            series_by_source,
            backfills_by_source,
            splice_cutoff,
        ) {
            synthesized_entries.push((key, synthesized));
        }
    }

    for (key, bars) in synthesized_entries {
        backfills_by_source.insert(key, bars);
    }
}

fn assemble_market_data(
    logical_tickers: &[String],
    mut series_by_source: HashMap<String, (PriceSeries, DataOrigin)>,
    mut backfills_by_source: HashMap<&'static str, Vec<DailyBar>>,
) -> MarketData {
    // Synthesize any stacked/leveraged backfills by immutably borrowing `series_by_source`
    // before the consumption loop below moves owned `PriceSeries` values on their last use.
    populate_synthetic_backfills(logical_tickers, &series_by_source, &mut backfills_by_source);

    // Count how many logical tickers share each primary feed so we move the `Vec<DailyBar>`
    // on the last use instead of cloning tens of thousands of bars per request.
    let mut remaining_uses: HashMap<&str, usize> = HashMap::with_capacity(series_by_source.len());
    for ticker in logical_tickers {
        let primary = PriceSource::resolve(ticker).primary_symbol();
        *remaining_uses.entry(primary).or_insert(0) += 1;
    }

    let mut bars_by_ticker = HashMap::with_capacity(logical_tickers.len());
    let mut coverage_by_ticker = HashMap::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        let source = PriceSource::resolve(ticker);
        let primary_sym = source.primary_symbol();
        let uses_left = remaining_uses
            .get_mut(primary_sym)
            .map(|c| {
                *c = c.saturating_sub(1);
                *c
            })
            .unwrap_or(0);

        let entry_opt = if uses_left == 0 {
            series_by_source.remove(primary_sym)
        } else {
            series_by_source.get(primary_sym).cloned()
        };

        if let Some((series, origin)) = entry_opt {
            let (bars, coverage) = source.materialize(ticker, series, origin, &backfills_by_source);
            coverage_by_ticker.insert(ticker.clone(), coverage);
            bars_by_ticker.insert(ticker.clone(), bars);
        }
    }
    MarketData {
        bars_by_ticker,
        coverage_by_ticker,
    }
}

impl MarketData {
    /// Resolves immutable [`MarketData`] for `logical_tickers`, reading from `store`, incrementally
    /// refreshing stale cached entries via [`PriceApi::fetch_range`], fetching cache misses in
    /// bounded fail-fast chunks from `api`, applying full proxies (`GLDM -> GLD`, `IBIT -> BTC-USD`,
    /// `ETHB -> ETH-USD`), and stitching store-only pre-inception index backfills.
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if any required source ticker fails to load or exceeds the
    /// per-request uncached-fetch budget.
    pub async fn load<A: PriceApi, S: DataStore>(
        logical_tickers: &[String],
        api: &A,
        store: &S,
        now_unix_secs: i64,
    ) -> Result<Self, MarketDataError> {
        Self::load_with_policy(
            logical_tickers,
            api,
            store,
            now_unix_secs,
            FreshnessPolicy::AppendIfStale,
        )
        .await
    }

    /// Resolves immutable [`MarketData`] using an explicit [`FreshnessPolicy`] (`CacheOnly` vs
    /// `AppendIfStale`).
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if any required source ticker fails to load or exceeds the
    /// per-request uncached-fetch budget.
    pub async fn load_with_policy<A: PriceApi, S: DataStore>(
        logical_tickers: &[String],
        api: &A,
        store: &S,
        now_unix_secs: i64,
        policy: FreshnessPolicy,
    ) -> Result<Self, MarketDataError> {
        let source_symbols = deduplicated_source_symbols(logical_tickers);
        let mut normalized_sources = Vec::with_capacity(source_symbols.len());
        for raw_sym in source_symbols {
            let normalized = normalize_ticker(&raw_sym)?;
            normalized_sources.push((raw_sym, normalized));
        }

        // Phase 1: check store concurrently (1 read per hit, zero upstream calls).
        let cache_tasks = normalized_sources.iter().map(|(raw_sym, norm)| async move {
            let res = store.ticker(norm).await;
            (raw_sym.clone(), norm.clone(), res)
        });
        let cache_results = join_all(cache_tasks).await;

        let mut series_by_source = HashMap::with_capacity(normalized_sources.len());
        let mut stale_hits: Vec<(String, String, i64)> = Vec::new();
        let mut misses: Vec<(String, String)> = Vec::new();
        for (raw_sym, norm, res) in cache_results {
            if let Some(series) = res?
                && !series.bars.is_empty()
            {
                if policy == FreshnessPolicy::AppendIfStale
                    && let Some(overlap_ts) = tail_refresh_start_ts(&series, now_unix_secs)
                {
                    stale_hits.push((raw_sym.clone(), norm, overlap_ts));
                }
                series_by_source.insert(raw_sym, (series, DataOrigin::Cache));
            } else {
                misses.push((raw_sym, norm));
            }
        }

        // Check negative-cache markers only for misses, failing fast before any outbound fetch.
        if !misses.is_empty() {
            let missing_tasks = misses.iter().map(|(_, norm)| async move {
                let res = store.is_missing(norm).await;
                (norm.clone(), res)
            });
            for (norm, res) in join_all(missing_tasks).await {
                if res? {
                    return Err(MarketDataError::NotFound { symbol: norm });
                }
            }
        }

        // Guard Cloudflare Workers Free's 50-subrequest ceiling before fanning out cold fetches.
        if misses.len() > MAX_UNCACHED_FETCHES_PER_REQUEST {
            return Err(MarketDataError::FetchBudgetExceeded {
                requested: misses.len(),
                limit: MAX_UNCACHED_FETCHES_PER_REQUEST,
            });
        }
        let uncached_onchain_count = misses
            .iter()
            .filter(|(_, norm)| parse_canonical_onchain(norm).is_some())
            .count();
        if uncached_onchain_count > MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST {
            return Err(MarketDataError::FetchBudgetExceeded {
                requested: uncached_onchain_count,
                limit: MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST,
            });
        }

        // Phase 1.5: incrementally tail-refresh stale cached entries, degrading gracefully to
        // existing cached bars on any transient upstream failure.
        for chunk in stale_hits.chunks(MAX_CONCURRENT_UPSTREAM_FETCHES) {
            let tail_tasks = chunk.iter().map(|(raw_sym, norm, overlap_ts)| async move {
                let res = api.fetch_range(norm, *overlap_ts, now_unix_secs).await;
                (raw_sym.clone(), norm.clone(), res)
            });
            let tail_results = join_all(tail_tasks).await;

            let mut to_save: Vec<(String, PriceSeries)> = Vec::new();
            let mut full_refetch: Vec<(String, String)> = Vec::new();

            for (raw_sym, norm, res) in tail_results {
                let Ok(tail) = res else {
                    continue;
                };
                let Some((cached, _)) = series_by_source.get(&raw_sym) else {
                    continue;
                };
                match merge_tail_bars(cached, &tail) {
                    TailMergeOutcome::UpToDate => {}
                    TailMergeOutcome::Appended(merged) => {
                        to_save.push((raw_sym, merged));
                    }
                    TailMergeOutcome::NeedsFullRefetch => {
                        full_refetch.push((raw_sym, norm));
                    }
                }
            }

            if !full_refetch.is_empty() {
                let full_tasks = full_refetch.into_iter().map(|(raw_sym, norm)| async move {
                    let res = api.fetch_full_history(&norm, now_unix_secs).await;
                    (raw_sym, res)
                });
                for (raw_sym, res) in join_all(full_tasks).await {
                    if let Ok(full_series) = res
                        && full_series.bars.len() >= 2
                    {
                        to_save.push((raw_sym, full_series));
                    }
                }
            }

            let save_tasks = to_save.into_iter().map(|(raw_sym, series)| async move {
                let meta_res = store.save_ticker(&series, now_unix_secs).await;
                (raw_sym, series, meta_res)
            });
            for (raw_sym, series, meta_res) in join_all(save_tasks).await {
                if let Ok(metadata) = meta_res {
                    series_by_source.insert(
                        raw_sym,
                        (PriceSeries { metadata, ..series }, DataOrigin::Upstream),
                    );
                }
            }
        }

        // Phase 2: fetch misses in bounded fail-fast chunks so a failing ticker aborts early
        // instead of fetching and persisting every remaining sibling.
        for chunk in misses.chunks(MAX_CONCURRENT_UPSTREAM_FETCHES) {
            let fetch_tasks = chunk.iter().map(|(raw_sym, norm)| async move {
                let res = api.fetch_full_history(norm, now_unix_secs).await;
                (raw_sym.clone(), norm.clone(), res)
            });
            let fetched = join_all(fetch_tasks).await;

            let mut valid_chunk: Vec<(String, PriceSeries)> = Vec::with_capacity(fetched.len());
            let mut first_err: Option<MarketDataError> = None;

            for (raw_sym, norm, res) in fetched {
                match res {
                    Ok(series) if series.bars.len() >= 2 => {
                        valid_chunk.push((raw_sym, series));
                    }
                    Ok(_) => {
                        let _ = store.mark_missing(&norm, now_unix_secs).await;
                        if first_err.is_none() {
                            first_err = Some(
                                crate::error::ParseError::NoValidPrices { symbol: norm }.into(),
                            );
                        }
                    }
                    Err(err @ MarketDataError::NotFound { .. }) => {
                        let _ = store.mark_missing(&norm, now_unix_secs).await;
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }

            if let Some(err) = first_err {
                return Err(err);
            }

            let save_tasks = valid_chunk.into_iter().map(|(raw_sym, series)| async move {
                let meta_res = store.save_ticker(&series, now_unix_secs).await;
                (raw_sym, series, meta_res)
            });
            for (raw_sym, series, meta_res) in join_all(save_tasks).await {
                let metadata = meta_res?;
                series_by_source.insert(
                    raw_sym,
                    (PriceSeries { metadata, ..series }, DataOrigin::Upstream),
                );
            }
        }

        let backfills_by_source = load_backfills_from_store(store, logical_tickers).await?;

        Ok(assemble_market_data(
            logical_tickers,
            series_by_source,
            backfills_by_source,
        ))
    }

    /// Reads already-stored tickers from `store` **without** invoking any upstream [`PriceApi`] or
    /// writing to `store`. Uncached tickers are omitted so public `GET` endpoints (like OG image
    /// generation) cannot be abused to trigger upstream fetches or KV writes.
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if reading from `store` fails.
    pub async fn load_cached<S: DataStore>(
        logical_tickers: &[String],
        store: &S,
    ) -> Result<Self, MarketDataError> {
        let source_symbols = deduplicated_source_symbols(logical_tickers);
        let tasks = source_symbols.into_iter().map(|sym| async move {
            let normalized = match normalize_ticker(&sym) {
                Ok(n) => n,
                Err(_) => return (sym, Ok(None)),
            };
            let res = store.ticker(&normalized).await;
            (sym, res)
        });
        let results = join_all(tasks).await;

        let mut series_by_source = HashMap::with_capacity(results.len());
        for (source_symbol, res) in results {
            if let Some(series) = res?
                && !series.bars.is_empty()
            {
                series_by_source.insert(source_symbol, (series, DataOrigin::Cache));
            }
        }

        let backfills_by_source = load_backfills_from_store(store, logical_tickers).await?;

        Ok(assemble_market_data(
            logical_tickers,
            series_by_source,
            backfills_by_source,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backtest::{RiskFreeSchedule, run_portfolio_backtest, validate_portfolio_request};
    use crate::models::{AllocationInput, BacktestRequest, RiskFreeRate};
    use crate::test_support::{block_on, make_bars};
    use std::cell::RefCell;

    struct InMemoryDataStore {
        entries: RefCell<HashMap<String, PriceSeries>>,
        missing: RefCell<HashSet<String>>,
    }

    impl InMemoryDataStore {
        fn empty() -> Self {
            Self {
                entries: RefCell::new(HashMap::new()),
                missing: RefCell::new(HashSet::new()),
            }
        }

        fn insert(&self, symbol: &str, bars: Vec<DailyBar>, synced_at: i64) {
            let series = PriceSeries::new(
                symbol,
                Some(format!("{symbol} ETF")),
                Some("USD".to_string()),
                bars,
                synced_at,
            );
            self.entries.borrow_mut().insert(symbol.to_string(), series);
        }

        fn with_entry(symbol: &str, bars: Vec<DailyBar>, synced_at: i64) -> Self {
            let store = Self::empty();
            store.insert(symbol, bars, synced_at);
            store
        }

        fn contains(&self, symbol: &str) -> bool {
            self.entries.borrow().contains_key(symbol)
        }
    }

    impl DataStore for InMemoryDataStore {
        async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
            Ok(self.entries.borrow().get(symbol).cloned())
        }

        async fn save_ticker(
            &self,
            series: &PriceSeries,
            synced_at: i64,
        ) -> Result<TickerMetadata, MarketDataError> {
            let metadata = TickerMetadata::from_bars(
                series.metadata.symbol.clone(),
                series.metadata.name.clone(),
                series.metadata.currency.clone(),
                &series.bars,
                synced_at,
            );
            self.entries.borrow_mut().insert(
                metadata.symbol.clone(),
                PriceSeries {
                    bars: series.bars.clone(),
                    metadata: metadata.clone(),
                    dividends: series.dividends.clone(),
                    splits: series.splits.clone(),
                },
            );
            Ok(metadata)
        }

        async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
            Ok(self.missing.borrow().contains(symbol))
        }

        async fn mark_missing(&self, symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
            self.missing.borrow_mut().insert(symbol.to_string());
            Ok(())
        }
    }

    struct FakePriceApi {
        responses: HashMap<String, PriceSeries>,
        calls: RefCell<Vec<String>>,
    }

    impl FakePriceApi {
        fn with_series(items: &[(&str, &[(&str, f64)])]) -> Self {
            let mut responses = HashMap::new();
            for &(symbol, pairs) in items {
                responses.insert(
                    symbol.to_string(),
                    PriceSeries::new(
                        symbol,
                        Some(format!("{symbol} Spot/ETF")),
                        Some("USD".to_string()),
                        make_bars(pairs),
                        0,
                    ),
                );
            }
            Self {
                responses,
                calls: RefCell::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl PriceApi for FakePriceApi {
        async fn fetch_full_history(
            &self,
            symbol: &str,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            self.calls.borrow_mut().push(symbol.to_string());
            self.responses
                .get(symbol)
                .cloned()
                .ok_or_else(|| MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                })
        }
    }

    #[test]
    fn serves_cached_ticker_without_calling_price_api_under_cache_only_policy() {
        let store = InMemoryDataStore::with_entry(
            "SPY",
            make_bars(&[("2020-01-02", 320.0), ("2020-01-03", 325.0)]),
            1_600_000_000,
        );
        let api = FakePriceApi::with_series(&[]);

        // CacheOnly policy never hits upstream even years later (offline CLI / replay mode).
        let md = block_on(MarketData::load_with_policy(
            &["spy".to_string()],
            &api,
            &store,
            1_900_000_000,
            FreshnessPolicy::CacheOnly,
        ))
        .unwrap();

        assert_eq!(md.coverage("spy").unwrap().origin, DataOrigin::Cache);
        assert_eq!(md.bars("spy").unwrap().len(), 2);
        assert!(api.calls().is_empty());
    }

    #[test]
    fn fetches_once_on_cache_miss_persists_and_hits_store_within_cooldown() {
        let api =
            FakePriceApi::with_series(&[("VTI", &[("2024-01-02", 240.0), ("2024-01-03", 242.0)])]);
        let store = InMemoryDataStore::empty();

        // 2024-01-04 12:00 UTC (before US market close -> 2024-01-03 is latest completed session)
        let first_ts = 1_704_369_600;
        let first = block_on(MarketData::load(
            &["vti".to_string()],
            &api,
            &store,
            first_ts,
        ))
        .unwrap();
        assert_eq!(first.coverage("vti").unwrap().origin, DataOrigin::Upstream);
        assert_eq!(first.bars("vti").unwrap().len(), 2);
        assert!(store.contains("VTI"));
        assert_eq!(api.calls(), vec!["VTI"]);

        let second = block_on(MarketData::load(
            &["VTI".to_string()],
            &api,
            &store,
            first_ts + 3_600,
        ))
        .unwrap();
        assert_eq!(second.coverage("VTI").unwrap().origin, DataOrigin::Cache);
        assert_eq!(second.bars("VTI").unwrap().len(), 2);
        assert_eq!(api.calls(), vec!["VTI"]);
    }

    #[test]
    fn tail_refresh_appends_new_bars_and_chains_adj_close_across_ex_dividend_without_full_refetch()
    {
        struct TailStubApi {
            tail_resp: PriceSeries,
            full_calls: RefCell<usize>,
            range_calls: RefCell<Vec<(String, i64)>>,
        }

        impl PriceApi for TailStubApi {
            async fn fetch_full_history(
                &self,
                _symbol: &str,
                _now_unix_secs: i64,
            ) -> Result<PriceSeries, MarketDataError> {
                *self.full_calls.borrow_mut() += 1;
                Err(MarketDataError::Upstream {
                    symbol: "VTI".to_string(),
                    detail: "unexpected full refetch".to_string(),
                })
            }

            async fn fetch_range(
                &self,
                symbol: &str,
                period1_unix_secs: i64,
                _now_unix_secs: i64,
            ) -> Result<PriceSeries, MarketDataError> {
                self.range_calls
                    .borrow_mut()
                    .push((symbol.to_string(), period1_unix_secs));
                Ok(self.tail_resp.clone())
            }
        }

        // Cached through Fri 2024-01-05 (close = 100, adj_close = 100)
        let store = InMemoryDataStore::with_entry(
            "VTI",
            vec![
                DailyBar {
                    date: "2024-01-04".to_string(),
                    close: 99.0,
                    adj_close: 99.0,
                },
                DailyBar {
                    date: "2024-01-05".to_string(),
                    close: 100.0,
                    adj_close: 100.0,
                },
            ],
            1_704_499_200, // 2024-01-06 00:00 UTC
        );

        // On Mon 2024-01-08, VTI goes ex-dividend $2.00 and closes flat ex-div at 98.0.
        // Yahoo backward-adjusts Fri adj_close to 98.0 while leaving Fri close = 100.0.
        let tail = PriceSeries::new(
            "VTI",
            Some("Vanguard Total Stock Market ETF".to_string()),
            Some("USD".to_string()),
            vec![
                DailyBar {
                    date: "2024-01-05".to_string(),
                    close: 100.0,
                    adj_close: 98.0,
                },
                DailyBar {
                    date: "2024-01-08".to_string(),
                    close: 98.0,
                    adj_close: 98.0,
                },
            ],
            0,
        );
        let api = TailStubApi {
            tail_resp: tail,
            full_calls: RefCell::new(0),
            range_calls: RefCell::new(Vec::new()),
        };

        // Tue 2024-01-09 15:00 UTC -> expects 2024-01-08
        let now_ts = 1_704_812_400;
        let md = block_on(MarketData::load(&["VTI".to_string()], &api, &store, now_ts)).unwrap();
        assert_eq!(*api.full_calls.borrow(), 0);
        assert_eq!(api.range_calls.borrow().len(), 1);

        let bars = md.bars("VTI").unwrap();
        assert_eq!(bars.len(), 3);
        // Historical Fri bar is untouched (append-only)
        assert!((bars[1].adj_close - 100.0).abs() < 1e-9);
        // Chained Mon bar preserves exact 0% total return (100 -> 100) and exact 2% dividend yield
        assert!((bars[2].close - 98.0).abs() < 1e-9);
        assert!((bars[2].adj_close - 100.0).abs() < 1e-9);
        let div_yields = crate::backtest::extract_daily_dividend_yields(bars);
        assert!((div_yields["2024-01-08"] - 0.02).abs() < 1e-9);
    }

    #[test]
    fn tail_refresh_detects_split_on_overlap_and_falls_back_to_full_refetch() {
        struct SplitStubApi {
            tail_resp: PriceSeries,
            full_resp: PriceSeries,
            full_calls: RefCell<usize>,
        }

        impl PriceApi for SplitStubApi {
            async fn fetch_full_history(
                &self,
                _symbol: &str,
                _now_unix_secs: i64,
            ) -> Result<PriceSeries, MarketDataError> {
                *self.full_calls.borrow_mut() += 1;
                Ok(self.full_resp.clone())
            }

            async fn fetch_range(
                &self,
                _symbol: &str,
                _period1_unix_secs: i64,
                _now_unix_secs: i64,
            ) -> Result<PriceSeries, MarketDataError> {
                Ok(self.tail_resp.clone())
            }
        }

        let store = InMemoryDataStore::with_entry(
            "NVDA",
            make_bars(&[("2024-06-06", 1200.0), ("2024-06-07", 1208.0)]),
            1_717_804_800,
        );
        // After 10:1 split on 2024-06-10, Yahoo reports split-adjusted 2024-06-07 close = 120.8
        let tail = PriceSeries::new(
            "NVDA",
            None,
            Some("USD".to_string()),
            make_bars(&[("2024-06-07", 120.8), ("2024-06-10", 121.8)]),
            0,
        );
        let full = PriceSeries::new(
            "NVDA",
            None,
            Some("USD".to_string()),
            make_bars(&[
                ("2024-06-06", 120.0),
                ("2024-06-07", 120.8),
                ("2024-06-10", 121.8),
            ]),
            0,
        );
        let api = SplitStubApi {
            tail_resp: tail,
            full_resp: full,
            full_calls: RefCell::new(0),
        };

        let md = block_on(MarketData::load(
            &["NVDA".to_string()],
            &api,
            &store,
            1_718_121_600, // 2024-06-11 16:00 UTC
        ))
        .unwrap();

        assert_eq!(*api.full_calls.borrow(), 1);
        let bars = md.bars("NVDA").unwrap();
        assert_eq!(bars.len(), 3);
        assert!((bars[0].close - 120.0).abs() < 1e-9);
        assert!((bars[2].close - 121.8).abs() < 1e-9);
    }

    #[test]
    fn tail_refresh_degrades_gracefully_on_upstream_error_and_enforces_onchain_budget() {
        let store = InMemoryDataStore::with_entry(
            "SPY",
            make_bars(&[("2024-01-02", 470.0), ("2024-01-03", 472.0)]),
            1_704_326_400,
        );
        // Empty FakePriceApi returns NotFound when tail refresh fires -> must still serve cached SPY!
        let api = FakePriceApi::with_series(&[]);
        let md = block_on(MarketData::load(
            &["SPY".to_string()],
            &api,
            &store,
            1_710_000_000,
        ))
        .unwrap();
        assert_eq!(md.coverage("SPY").unwrap().origin, DataOrigin::Cache);
        assert_eq!(md.bars("SPY").unwrap().len(), 2);

        // Requesting 4 uncached on-chain tokens in one invocation trips MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST (3)
        let empty_store = InMemoryDataStore::empty();
        let budget_api = FakePriceApi::with_series(&[]);
        let tickers = vec![
            "base:0x1111111111111111111111111111111111111111".to_string(),
            "base:0x2222222222222222222222222222222222222222".to_string(),
            "base:0x3333333333333333333333333333333333333333".to_string(),
            "base:0x4444444444444444444444444444444444444444".to_string(),
        ];
        let err = block_on(MarketData::load(
            &tickers,
            &budget_api,
            &empty_store,
            1_710_000_000,
        ))
        .unwrap_err();
        assert!(matches!(
            err,
            MarketDataError::FetchBudgetExceeded {
                requested: 4,
                limit: MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST
            }
        ));
        assert!(budget_api.calls().is_empty());
    }

    #[test]
    fn propagates_not_found_without_writing_to_store() {
        let api = FakePriceApi::with_series(&[]);
        let store = InMemoryDataStore::empty();

        let err = block_on(MarketData::load(
            &["NOPE".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .unwrap_err();
        assert!(matches!(err, MarketDataError::NotFound { ref symbol } if symbol == "NOPE"));
        assert!(!store.contains("NOPE"));
    }

    #[test]
    fn rejects_single_bar_upstream_series_without_persisting_to_store() {
        let api = FakePriceApi::with_series(&[("NEWIPO", &[("2026-12-07", 50.0)])]);
        let store = InMemoryDataStore::empty();

        let err = block_on(MarketData::load(
            &["NEWIPO".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .unwrap_err();
        assert!(matches!(
            err,
            MarketDataError::Parse(crate::error::ParseError::NoValidPrices { ref symbol })
                if symbol == "NEWIPO"
        ));
        assert!(!store.contains("NEWIPO"));
    }

    fn assert_market_data_proxies_etf_through_backtest(
        etf_ticker: &str,
        expected_proxy: &str,
        expected_expense_ratio_pct: f64,
        proxy_bars: &[(&str, f64)],
    ) {
        let api = FakePriceApi::with_series(&[(expected_proxy, proxy_bars)]);
        let store = InMemoryDataStore::empty();

        let req = BacktestRequest {
            portfolio: crate::portfolio::Portfolio::from_flat(
                etf_ticker,
                &[AllocationInput {
                    ticker: etf_ticker.into(),
                    weight: 100.0,
                }],
                None,
            ),
            initial_capital: 10_000.0,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
            align_to_benchmarks: false,
            include_benchmarks: true,
            start_date: None,
            end_date: None,
        };
        let spec = validate_portfolio_request(&req).unwrap();
        let logical = spec.leaf_tickers();

        let market_data =
            block_on(MarketData::load(&logical, &api, &store, 1_700_000_000)).unwrap();
        assert_eq!(api.calls(), vec![expected_proxy]);
        assert!(store.contains(expected_proxy));

        let res = run_portfolio_backtest(&req, spec, RiskFreeSchedule::Constant(0.0), &market_data)
            .unwrap();

        assert_eq!(res.start_date, proxy_bars[0].0);
        assert_eq!(res.end_date, proxy_bars.last().unwrap().0);
        assert_eq!(res.ticker_coverage[0].ticker, etf_ticker);
        assert_eq!(
            res.ticker_coverage[0].proxy_ticker.as_deref(),
            Some(expected_proxy)
        );
        let expected_final = 10_000.0 * (proxy_bars.last().unwrap().1 / proxy_bars[0].1);
        assert!((res.portfolio.metrics.final_value - expected_final).abs() < 1e-6);
        assert!(
            (res.portfolio.expense_ratio_pct.unwrap() - expected_expense_ratio_pct).abs() < 1e-6
        );
    }

    #[test]
    fn market_data_loads_gld_history_when_portfolio_holds_gldm() {
        assert_market_data_proxies_etf_through_backtest(
            "GLDM",
            "GLD",
            0.10,
            &[
                ("2017-12-01", 120.0),
                ("2018-01-02", 126.0),
                ("2018-06-01", 132.0),
            ],
        );
    }

    #[test]
    fn market_data_loads_btc_history_when_portfolio_holds_ibit() {
        assert_market_data_proxies_etf_through_backtest(
            "IBIT",
            "BTC-USD",
            0.25,
            &[
                ("2017-12-01", 10_000.0),
                ("2018-01-02", 15_000.0),
                ("2018-06-01", 12_000.0),
            ],
        );
    }

    #[test]
    fn market_data_loads_eth_history_when_portfolio_holds_ethb() {
        assert_market_data_proxies_etf_through_backtest(
            "ETHB",
            "ETH-USD",
            0.25,
            &[
                ("2017-12-01", 450.0),
                ("2018-01-02", 900.0),
                ("2018-06-01", 675.0),
            ],
        );
    }

    #[test]
    fn deduplicates_upstream_fetch_when_both_etf_and_proxy_are_requested() {
        let api =
            FakePriceApi::with_series(&[("GLD", &[("2020-01-02", 140.0), ("2020-01-03", 142.0)])]);
        let store = InMemoryDataStore::empty();

        let loaded = block_on(MarketData::load(
            &["GLDM".to_string(), "GLD".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .unwrap();

        assert_eq!(api.calls(), vec!["GLD"]);
        assert_eq!(loaded.bars_by_ticker["GLDM"].len(), 2);
        assert_eq!(loaded.bars_by_ticker["GLD"].len(), 2);
        assert_eq!(
            loaded.coverage_by_ticker["GLDM"].proxy_ticker.as_deref(),
            Some("GLD")
        );
        assert_eq!(loaded.coverage_by_ticker["GLD"].proxy_ticker, None);
    }

    #[test]
    fn load_cached_reads_only_cached_entries_and_omits_misses() {
        let store = InMemoryDataStore::with_entry(
            "GLD",
            make_bars(&[("2020-01-02", 140.0), ("2020-01-03", 142.0)]),
            1_700_000_000,
        );

        let loaded = block_on(MarketData::load_cached(
            &["GLDM".to_string(), "UNCACHED".to_string()],
            &store,
        ))
        .unwrap();

        assert_eq!(loaded.bars_by_ticker.len(), 1);
        assert_eq!(loaded.bars_by_ticker["GLDM"].len(), 2);
        assert!(!loaded.bars_by_ticker.contains_key("UNCACHED"));
        assert!(!store.contains("UNCACHED"));
    }

    #[test]
    fn stitches_pre_inception_index_from_store_preserving_dividend_ratio_and_fee_drag() {
        let live_dbmf = vec![
            DailyBar {
                date: "2019-05-08".into(),
                close: 25.0,
                adj_close: 20.0, // ratio = 0.80
            },
            DailyBar {
                date: "2020-05-08".into(),
                close: 25.0,
                adj_close: 21.0, // ratio steps to 0.84 (~4.76% real ETF distribution)
            },
        ];
        let idx_ussv = make_bars(&[
            ("2018-05-08", 100.0),
            ("2019-05-08", 110.0), // +10% gross over 1.00 years
            ("2020-05-08", 115.0), // post-inception index bar must be ignored
        ]);

        let store = InMemoryDataStore::with_entry("IDX-KF-USSV", idx_ussv, 1_700_000_000);
        store.insert("AVUV", live_dbmf.clone(), 1_700_000_000);

        let api = FakePriceApi::with_series(&[]);
        let loaded = block_on(MarketData::load(
            &["AVUV".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .expect("stitched load");

        assert!(api.calls().is_empty());
        let bars = &loaded.bars_by_ticker["AVUV"];
        assert_eq!(bars.len(), 3);
        assert_eq!(bars[0].date, "2018-05-08");
        assert_eq!(bars[1].date, "2019-05-08");
        assert_eq!(bars[2].date, "2020-05-08");

        // Live bars are completely untouched.
        assert!((bars[1].adj_close - 20.0).abs() < 1e-12);
        assert!((bars[2].adj_close - 21.0).abs() < 1e-12);

        // Pre-inception return reflects +10% gross minus 25 bps/yr fee drag over 365 days.
        let dt_years = 365.0 / 365.25;
        let expected_net_factor = 1.10 * (1.0 - 0.0025_f64).powf(dt_years);
        let actual_net_factor = bars[1].adj_close / bars[0].adj_close;
        assert!(
            (actual_net_factor - expected_net_factor).abs() < 1e-6,
            "expected net factor {expected_net_factor:.6}, got {actual_net_factor:.6}"
        );

        // Dividend ratio continuity: stitched bar preserves 0.80 ratio so live ETF dividend is intact.
        assert!((bars[0].adj_close / bars[0].close - 0.80).abs() < 1e-9);
        let div_yields = crate::backtest::extract_daily_dividend_yields(bars.iter());
        assert_eq!(div_yields.len(), 1);
        assert!(div_yields.contains_key("2020-05-08"));

        assert_eq!(
            loaded.coverage_by_ticker["AVUV"].proxy_ticker.as_deref(),
            Some("Ken French US Small Value pre-2019-05-08")
        );
    }

    #[test]
    fn falls_back_to_live_etf_without_hitting_api_when_backfill_index_is_missing_from_store() {
        let api =
            FakePriceApi::with_series(&[("DBMF", &[("2019-05-08", 25.0), ("2020-05-08", 27.0)])]);
        let store = InMemoryDataStore::empty();

        let loaded = block_on(MarketData::load(
            &["DBMF".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .expect("live fallback");

        // Must never attempt to fetch store-only IDX-SGCTA from Yahoo Finance.
        assert_eq!(api.calls(), vec!["DBMF"]);
        assert_eq!(loaded.bars_by_ticker["DBMF"].len(), 2);
        assert_eq!(loaded.coverage_by_ticker["DBMF"].proxy_ticker, None);
    }

    #[test]
    fn price_source_resolves_direct_proxy_and_stitched_backfills_declaratively() {
        assert_eq!(PriceSource::resolve("VT"), PriceSource::live("VT"));
        assert_eq!(PriceSource::resolve("GLDM"), PriceSource::proxy("GLD"));
        assert_eq!(PriceSource::resolve("IBIT"), PriceSource::proxy("BTC-USD"));
        assert_eq!(PriceSource::resolve("ETHB"), PriceSource::proxy("ETH-USD"));

        assert_eq!(
            PriceSource::resolve("DBMF"),
            PriceSource::live("DBMF").backfill_index("IDX-SGCTA", "SG CTA", 0.0)
        );
        assert_eq!(
            PriceSource::resolve("CLSE"),
            PriceSource::live("CLSE").backfill_index("IDX-MARNX", "MARNX", 0.0)
        );
        assert_eq!(
            PriceSource::resolve("AVUV"),
            PriceSource::live("AVUV").backfill_index(
                "IDX-KF-USSV",
                "Ken French US Small Value",
                25.0
            )
        );
        assert_eq!(
            PriceSource::resolve("AVDV"),
            PriceSource::live("AVDV").backfill_index(
                "IDX-KF-INTLSV",
                "Ken French Intl Small Value",
                36.0
            )
        );
        assert_eq!(
            PriceSource::resolve("SPMO"),
            PriceSource::live("SPMO").backfill_index(
                "IDX-KF-USMOM",
                "Ken French US Momentum",
                13.0
            )
        );
    }

    #[test]
    fn price_source_before_cutoff_splices_index_strictly_prior_to_explicit_date() {
        let live = make_bars(&[
            ("2018-06-01", 90.0),
            ("2019-01-02", 100.0),
            ("2020-01-02", 120.0),
        ]);
        let index = make_bars(&[
            ("2017-01-03", 50.0),
            ("2018-06-01", 60.0),
            ("2019-01-02", 80.0),
        ]);

        let source = PriceSource::live("TEST")
            .backfill_index("IDX-TEST", "Test Index", 0.0)
            .before("2019-01-02");
        let backfills = HashMap::from([("IDX-TEST", index)]);
        let primary =
            PriceSeries::new("TEST", Some("Test ETF".into()), Some("USD".into()), live, 0);

        let (bars, coverage) = source.materialize("TEST", primary, DataOrigin::Cache, &backfills);
        let dates: Vec<&str> = bars.iter().map(|b| b.date.as_str()).collect();
        assert_eq!(
            dates,
            vec!["2017-01-03", "2018-06-01", "2019-01-02", "2020-01-02"]
        );
        // Anchor is 2019-01-02 (index 80 -> live 100, scale 1.25): 2017-01-03 becomes 50 * 1.25 = 62.5.
        assert!((bars[0].adj_close - 62.5).abs() < 1e-9);
        assert!((bars[1].adj_close - 75.0).abs() < 1e-9);
        assert!((bars[2].adj_close - 100.0).abs() < 1e-9);
        assert_eq!(
            coverage.proxy_ticker.as_deref(),
            Some("Test Index pre-2019-01-02")
        );
    }

    #[test]
    fn negatively_caches_not_found_so_repeated_lookups_skip_price_api() {
        let api = FakePriceApi::with_series(&[]);
        let store = InMemoryDataStore::empty();
        let tickers = vec!["NOPE".to_string()];

        let first = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_000));
        assert!(matches!(
            first,
            Err(MarketDataError::NotFound { ref symbol }) if symbol == "NOPE"
        ));
        assert_eq!(api.calls(), vec!["NOPE"]);

        // Replaying the same nonexistent ticker must hit the negative cache with zero PriceApi calls.
        let second = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_060));
        assert!(matches!(
            second,
            Err(MarketDataError::NotFound { ref symbol }) if symbol == "NOPE"
        ));
        assert_eq!(api.calls(), vec!["NOPE"]);
    }

    #[test]
    fn load_fetches_cache_misses_in_bounded_chunks_and_stops_early_on_error() {
        let bars = &[("2024-01-02", 100.0), ("2024-01-03", 101.0)];
        // 8 tickers requested: BAD1 fails in the first chunk (chunk size 4), so tickers in
        // chunk 2 (AAA5..AAA8) must never be fetched from PriceApi or written to DataStore.
        let api = FakePriceApi::with_series(&[
            ("AAA1", bars),
            ("AAA2", bars),
            ("AAA3", bars),
            ("AAA5", bars),
            ("AAA6", bars),
            ("AAA7", bars),
            ("AAA8", bars),
        ]);
        let store = InMemoryDataStore::empty();
        let tickers: Vec<String> = [
            "BAD1", "AAA1", "AAA2", "AAA3", "AAA5", "AAA6", "AAA7", "AAA8",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();

        let err = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_000)).unwrap_err();
        assert!(matches!(err, MarketDataError::NotFound { ref symbol } if symbol == "BAD1"));
        assert!(
            api.calls().len() <= MAX_CONCURRENT_UPSTREAM_FETCHES,
            "expected bounded first chunk, got calls: {:?}",
            api.calls()
        );
        assert!(!store.contains("AAA5"));
        assert!(!store.contains("AAA1"));
    }

    #[test]
    fn load_cached_ignores_negative_cache_tombstones() {
        let api = FakePriceApi::with_series(&[]);
        let store = InMemoryDataStore::empty();
        let _ = block_on(MarketData::load(
            &["NOPE".to_string()],
            &api,
            &store,
            1_700_000_000,
        ));

        let md = block_on(MarketData::load_cached(&["NOPE".to_string()], &store)).unwrap();
        assert!(md.bars("NOPE").is_none());
    }

    #[test]
    fn price_source_resolves_gde_with_synthetic_90_90_spy_gld_backfill() {
        assert_eq!(
            PriceSource::resolve("GDE"),
            PriceSource::live("GDE").backfill_portfolio(
                gde_backfill_portfolio(),
                "90% SPY + 90% GLD",
                0.0,
            )
        );
    }

    #[test]
    fn synthesizes_and_stitches_gde_pre_inception_bars_from_spy_gld_and_irx() {
        let live_gde = vec![
            DailyBar {
                date: "2022-03-17".into(),
                close: 25.0,
                adj_close: 20.0, // ratio = 0.80
            },
            DailyBar {
                date: "2022-03-18".into(),
                close: 26.0,
                adj_close: 21.84, // ratio steps to 0.84 (live ETF distribution preserved)
            },
        ];
        // Pre-inception: 2021-03-17 -> 2022-03-17
        // 50/50 SPY+GLD at 1.8x leverage ($9k SPY + $9k GLD, $8k debt at ^IRX 5.0% + 0.25% spread):
        // SPY +10%, GLD +20% -> r_syn = 0.9*0.10 + 0.9*0.20 - 0.8*(0.0525/252)
        let spy_bars = make_bars(&[
            ("2021-03-17", 100.0),
            ("2022-03-17", 110.0),
            ("2022-03-18", 112.0),
        ]);
        let gld_bars = make_bars(&[
            ("2021-03-17", 100.0),
            ("2022-03-17", 120.0),
            ("2022-03-18", 121.0),
        ]);
        let irx_bars = make_bars(&[
            ("2021-03-17", 5.0),
            ("2022-03-17", 5.0),
            ("2022-03-18", 5.0),
        ]);

        let store = InMemoryDataStore::with_entry("GDE", live_gde, 1_700_000_000);
        store.insert("SPY", spy_bars, 1_700_000_000);
        store.insert("GLD", gld_bars, 1_700_000_000);
        store.insert("^IRX", irx_bars, 1_700_000_000);

        let api = FakePriceApi::with_series(&[]);
        let loaded = block_on(MarketData::load(
            &["GDE".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .expect("synthesized GDE load");

        assert!(api.calls().is_empty());
        let bars = &loaded.bars_by_ticker["GDE"];
        assert_eq!(bars.len(), 3);
        assert_eq!(bars[0].date, "2021-03-17");
        assert_eq!(bars[1].date, "2022-03-17");
        assert_eq!(bars[2].date, "2022-03-18");

        // Live GDE bars are completely untouched.
        assert!((bars[1].adj_close - 20.0).abs() < 1e-12);
        assert!((bars[2].adj_close - 21.84).abs() < 1e-12);

        // Pre-inception return matches the 2-slice 1.8x leveraged portfolio (50% SPY / 50% GLD,
        // 0.80x debt financed at ^IRX + 0.25% spread).
        let expected_net = 1.0 + 0.9 * 0.10 + 0.9 * 0.20 - 0.8 * (0.0525 / 252.0);
        let actual_net = bars[1].adj_close / bars[0].adj_close;
        assert!(
            (actual_net - expected_net).abs() < 1e-6,
            "expected net factor {expected_net:.6}, got {actual_net:.6}"
        );

        // Dividend ratio continuity across splice prevents false dividend on inception date.
        assert!((bars[0].adj_close / bars[0].close - 0.80).abs() < 1e-9);
        assert_eq!(
            loaded.coverage_by_ticker["GDE"].proxy_ticker.as_deref(),
            Some("90% SPY + 90% GLD pre-2022-03-17")
        );
    }

    #[test]
    fn load_cached_degrades_gracefully_to_live_gde_when_synthetic_leg_missing() {
        let store = InMemoryDataStore::with_entry(
            "GDE",
            make_bars(&[("2022-03-17", 25.0), ("2022-03-18", 25.5)]),
            1_700_000_000,
        );

        let loaded = block_on(MarketData::load_cached(&["GDE".to_string()], &store))
            .expect("graceful fallback");

        assert_eq!(loaded.bars_by_ticker["GDE"].len(), 2);
        assert_eq!(loaded.coverage_by_ticker["GDE"].proxy_ticker, None);
    }

    #[test]
    fn deduplicates_fetches_when_portfolio_holds_gde_alongside_spy_and_irx() {
        let api = FakePriceApi::with_series(&[
            ("GDE", &[("2022-03-17", 25.0), ("2022-03-18", 26.0)]),
            (
                "SPY",
                &[
                    ("2021-03-17", 100.0),
                    ("2022-03-17", 110.0),
                    ("2022-03-18", 111.0),
                ],
            ),
            (
                "GLD",
                &[
                    ("2021-03-17", 100.0),
                    ("2022-03-17", 105.0),
                    ("2022-03-18", 106.0),
                ],
            ),
            (
                "^IRX",
                &[
                    ("2021-03-17", 1.0),
                    ("2022-03-17", 1.0),
                    ("2022-03-18", 1.0),
                ],
            ),
        ]);
        let store = InMemoryDataStore::empty();

        let loaded = block_on(MarketData::load(
            &["GDE".to_string(), "SPY".to_string(), "^IRX".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .expect("deduplicated load");

        let mut calls = api.calls();
        calls.sort();
        assert_eq!(calls, vec!["GDE", "GLD", "SPY", "^IRX"]);
        assert_eq!(loaded.bars_by_ticker["GDE"].len(), 3);
        assert_eq!(loaded.bars_by_ticker["SPY"].len(), 3);
        assert_eq!(loaded.bars_by_ticker["^IRX"].len(), 3);
    }

    #[test]
    fn price_source_resolves_rsbt_and_rsst_with_portfolio_backfills() {
        assert_eq!(
            PriceSource::resolve("RSBT"),
            PriceSource::live("RSBT").backfill_portfolio(
                rsbt_backfill_portfolio(),
                "100% BND + 100% DBMF",
                0.0,
            )
        );
        assert_eq!(
            PriceSource::resolve("RSST"),
            PriceSource::live("RSST").backfill_portfolio(
                rsst_backfill_portfolio(),
                "100% SPY + 100% DBMF",
                0.0,
            )
        );
    }

    #[test]
    fn stitches_rsbt_pre_inception_back_through_dbmfs_stored_sg_cta_index() {
        let store = InMemoryDataStore::with_entry(
            "RSBT",
            make_bars(&[("2023-02-08", 20.0), ("2023-02-09", 20.5)]),
            1_700_000_000,
        );
        store.insert(
            "BND",
            make_bars(&[
                ("2008-01-02", 75.0),
                ("2019-05-08", 80.0),
                ("2023-02-08", 74.0),
                ("2023-02-09", 74.2),
            ]),
            1_700_000_000,
        );
        store.insert(
            "DBMF",
            make_bars(&[
                ("2019-05-08", 25.0),
                ("2023-02-08", 28.0),
                ("2023-02-09", 28.1),
            ]),
            1_700_000_000,
        );
        store.insert(
            "IDX-SGCTA",
            make_bars(&[("2008-01-02", 100.0), ("2019-05-08", 140.0)]),
            1_700_000_000,
        );
        store.insert(
            "^IRX",
            make_bars(&[
                ("2008-01-02", 3.0),
                ("2019-05-08", 2.4),
                ("2023-02-08", 4.6),
                ("2023-02-09", 4.6),
            ]),
            1_700_000_000,
        );

        let api = FakePriceApi::with_series(&[]);
        let loaded = block_on(MarketData::load(
            &["RSBT".to_string()],
            &api,
            &store,
            1_700_000_000,
        ))
        .expect("RSBT load with chained DBMF index backfill");

        assert!(api.calls().is_empty());
        let bars = &loaded.bars_by_ticker["RSBT"];
        let dates: Vec<&str> = bars.iter().map(|b| b.date.as_str()).collect();
        assert_eq!(
            dates,
            vec!["2008-01-02", "2019-05-08", "2023-02-08", "2023-02-09"]
        );
        assert!((bars[2].adj_close - 20.0).abs() < 1e-12);
        assert!((bars[3].adj_close - 20.5).abs() < 1e-12);
        assert_eq!(
            loaded.coverage_by_ticker["RSBT"].proxy_ticker.as_deref(),
            Some("100% BND + 100% DBMF pre-2023-02-08")
        );
    }
}
