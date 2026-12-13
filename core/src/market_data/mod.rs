//! Hexagonal market-data ports ([`PriceApi`], [`DataStore`]), declarative [`PriceSource`] rules,
//! append-only freshness checks, and immutable [`MarketData`] loaders parameterized by
//! [`AssetCatalog`].

mod freshness;
mod source;
mod stitch;
#[cfg(test)]
mod tests;

pub use crate::models::DataOrigin;
pub use freshness::{
    FreshnessPolicy, MIN_REFRESH_COOLDOWN_SECS, TailMergeOutcome, expected_latest_session_date,
    merge_tail_bars, tail_refresh_start_ts,
};
pub use source::{
    Backfill, BackfillSource, InceptionMode, PriceFeedRule, PriceSource, SpliceBoundary,
    dbmf_backfill_portfolio, gde_backfill_portfolio, rsbt_backfill_portfolio,
    rsst_backfill_portfolio,
};
pub use stitch::{
    stitch_pre_inception_bars, synthesize_portfolio_bars, synthesize_portfolio_bars_with_catalog,
};

use crate::catalog::AssetCatalog;
use crate::error::MarketDataError;
use crate::models::{DailyBar, PriceSeries, TickerCoverage, TickerMetadata};
use crate::onchain::{parse_canonical_onchain, parse_defillama_coingecko_id};
use crate::yahoo_parse::normalize_ticker;
use futures_util::future::join_all;
use std::collections::HashMap;
use std::future::Future;

/// Maximum number of concurrent upstream [`PriceApi`] fetches per [`MarketData::load`] batch.
pub const MAX_CONCURRENT_UPSTREAM_FETCHES: usize = 4;
/// Maximum number of total deduplicated source symbols resolved (even from cache) in a single
/// request, preventing KV/disk read storms from large transitive `price_feeds` graphs before
/// fetch-budget checks run.
pub const MAX_TOTAL_SOURCE_SYMBOLS: usize = 48;
/// Maximum number of cold (uncached) ticker fetches allowed in a single request.
/// Sized above the largest starter portfolio (15 unique feeds including `DBMF` + `^IRX`) and custom
/// stitched pairs while staying safely under Cloudflare Workers' 50-subrequest free-tier cap.
pub const MAX_UNCACHED_FETCHES_PER_REQUEST: usize = 16;
/// Stricter cold-fetch cap for on-chain DEX assets (each up to 8 HTTP subrequests).
pub const MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST: usize = 3;
/// Maximum weighted upstream subrequest cost for cold fetches (including Phase 2.5 auto-DefiLlama):
/// Yahoo = 1, DefiLlama = 3, GeckoTerminal on-chain = 8. Leaves headroom for KV reads/writes
/// under Cloudflare Workers' 50-subrequest free-tier limit.
pub const MAX_UPSTREAM_SUBREQUEST_WEIGHT_PER_REQUEST: usize = 36;
/// Maximum number of stale cached series incrementally tail-refreshed in a single request
/// (excess stale entries are served from cache until a subsequent request).
pub const MAX_STALE_REFRESHES_PER_REQUEST: usize = 16;

const WEIGHT_YAHOO_FETCH: usize = 1;
const WEIGHT_DEFILLAMA_FETCH: usize = 3;
const WEIGHT_ONCHAIN_FETCH: usize = 8;

fn upstream_fetch_weight(normalized_symbol: &str) -> usize {
    if parse_canonical_onchain(normalized_symbol).is_some() {
        WEIGHT_ONCHAIN_FETCH
    } else if parse_defillama_coingecko_id(normalized_symbol).is_some() {
        WEIGHT_DEFILLAMA_FETCH
    } else {
        WEIGHT_YAHOO_FETCH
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

impl MarketData {
    /// Resolves immutable [`MarketData`] using [`FreshnessPolicy::AppendIfStale`] and
    /// [`AssetCatalog::default`].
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

    /// Resolves immutable [`MarketData`] using an explicit [`FreshnessPolicy`] and
    /// [`AssetCatalog::default`].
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
        let catalog = AssetCatalog::default();
        Self::load_with_catalog(logical_tickers, api, store, now_unix_secs, policy, &catalog).await
    }

    /// Resolves immutable [`MarketData`] using both an explicit [`FreshnessPolicy`] and an
    /// injected [`AssetCatalog`].
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if any required source ticker fails to load or exceeds the
    /// per-request uncached-fetch budget.
    pub async fn load_with_catalog<A: PriceApi, S: DataStore>(
        logical_tickers: &[String],
        api: &A,
        store: &S,
        now_unix_secs: i64,
        policy: FreshnessPolicy,
        catalog: &AssetCatalog,
    ) -> Result<Self, MarketDataError> {
        let source_symbols = stitch::deduplicated_source_symbols(logical_tickers, catalog);
        if source_symbols.len() > MAX_TOTAL_SOURCE_SYMBOLS {
            return Err(MarketDataError::FetchBudgetExceeded {
                requested: source_symbols.len(),
                limit: MAX_TOTAL_SOURCE_SYMBOLS,
            });
        }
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
        let phase2_subrequest_weight: usize = misses
            .iter()
            .map(|(_, norm)| upstream_fetch_weight(norm))
            .sum();
        if phase2_subrequest_weight > MAX_UPSTREAM_SUBREQUEST_WEIGHT_PER_REQUEST {
            return Err(MarketDataError::FetchBudgetExceeded {
                requested: misses.len(),
                limit: MAX_UPSTREAM_SUBREQUEST_WEIGHT_PER_REQUEST / WEIGHT_DEFILLAMA_FETCH,
            });
        }

        // Phase 1.5: incrementally tail-refresh up to MAX_STALE_REFRESHES_PER_REQUEST stale
        // cached entries (any excess stale entries continue to be served from cache).
        stale_hits.truncate(MAX_STALE_REFRESHES_PER_REQUEST);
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

        // Phase 2: fetch misses in bounded fail-fast chunks.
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

        // Phase 2.5: load separated DefiLlama pre-inception series (`bars:dl:coingecko:<id>`)
        // for any on-chain GeckoTerminal asset whose catalog rule permits automatic backfilling.
        let auto_dl_symbols =
            stitch::auto_defillama_symbols(logical_tickers, &series_by_source, catalog);
        if !auto_dl_symbols.is_empty() {
            let dl_cache_tasks = auto_dl_symbols.iter().map(|sym| async move {
                let res = store.ticker(sym).await;
                (sym.clone(), res)
            });
            let mut dl_misses = Vec::new();
            for (dl_sym, res) in join_all(dl_cache_tasks).await {
                if let Ok(Some(series)) = res
                    && !series.bars.is_empty()
                {
                    series_by_source.insert(dl_sym, (series, DataOrigin::Cache));
                } else {
                    dl_misses.push(dl_sym);
                }
            }

            let remaining_weight =
                MAX_UPSTREAM_SUBREQUEST_WEIGHT_PER_REQUEST.saturating_sub(phase2_subrequest_weight);
            let max_auto_dl_fetches = remaining_weight / WEIGHT_DEFILLAMA_FETCH;
            if dl_misses.len() > max_auto_dl_fetches {
                dl_misses.truncate(max_auto_dl_fetches);
            }

            if !dl_misses.is_empty() {
                for chunk in dl_misses.chunks(MAX_CONCURRENT_UPSTREAM_FETCHES) {
                    let fetch_tasks = chunk.iter().map(|dl_sym| async move {
                        if matches!(store.is_missing(dl_sym).await, Ok(true)) {
                            return (dl_sym.clone(), None);
                        }
                        match api.fetch_full_history(dl_sym, now_unix_secs).await {
                            Ok(series) if !series.bars.is_empty() => (dl_sym.clone(), Some(series)),
                            Ok(_) | Err(MarketDataError::NotFound { .. }) => {
                                let _ = store.mark_missing(dl_sym, now_unix_secs).await;
                                (dl_sym.clone(), None)
                            }
                            Err(_) => (dl_sym.clone(), None),
                        }
                    });
                    let fetched_dl = join_all(fetch_tasks).await;
                    let save_tasks = fetched_dl
                        .into_iter()
                        .filter_map(|(sym, opt)| opt.map(|series| (sym, series)))
                        .map(|(sym, series)| async move {
                            let meta_res = store.save_ticker(&series, now_unix_secs).await;
                            (sym, series, meta_res)
                        });
                    for (sym, series, meta_res) in join_all(save_tasks).await {
                        let stored = match meta_res {
                            Ok(metadata) => PriceSeries { metadata, ..series },
                            Err(_) => series,
                        };
                        series_by_source.insert(sym, (stored, DataOrigin::Upstream));
                    }
                }
            }
        }

        let backfills_by_source =
            stitch::load_backfills_from_store(store, logical_tickers, catalog).await?;

        Ok(stitch::assemble_market_data(
            logical_tickers,
            series_by_source,
            backfills_by_source,
            catalog,
        ))
    }

    /// Reads already-stored tickers from `store` without invoking any upstream [`PriceApi`],
    /// using [`AssetCatalog::default`].
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if reading from `store` fails.
    pub async fn load_cached<S: DataStore>(
        logical_tickers: &[String],
        store: &S,
    ) -> Result<Self, MarketDataError> {
        let catalog = AssetCatalog::default();
        Self::load_cached_with_catalog(logical_tickers, store, &catalog).await
    }

    /// Reads already-stored tickers from `store` without invoking any upstream [`PriceApi`],
    /// using an explicit [`AssetCatalog`].
    ///
    /// # Errors
    /// Returns [`MarketDataError`] if reading from `store` fails.
    pub async fn load_cached_with_catalog<S: DataStore>(
        logical_tickers: &[String],
        store: &S,
        catalog: &AssetCatalog,
    ) -> Result<Self, MarketDataError> {
        let source_symbols = stitch::deduplicated_source_symbols(logical_tickers, catalog);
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

        let auto_dl_symbols =
            stitch::auto_defillama_symbols(logical_tickers, &series_by_source, catalog);
        if !auto_dl_symbols.is_empty() {
            let dl_tasks = auto_dl_symbols.into_iter().map(|sym| async move {
                let res = store.ticker(&sym).await;
                (sym, res)
            });
            for (sym, res) in join_all(dl_tasks).await {
                if let Ok(Some(series)) = res
                    && !series.bars.is_empty()
                {
                    series_by_source.insert(sym, (series, DataOrigin::Cache));
                }
            }
        }

        let backfills_by_source =
            stitch::load_backfills_from_store(store, logical_tickers, catalog).await?;

        Ok(stitch::assemble_market_data(
            logical_tickers,
            series_by_source,
            backfills_by_source,
            catalog,
        ))
    }
}
