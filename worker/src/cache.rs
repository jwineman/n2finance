//! Cloudflare KV implementation of [`backtester_core::market_data::DataStore`].

use backtester_core::error::MarketDataError;
use backtester_core::market_data::DataStore;
use backtester_core::models::{DailyBar, PriceSeries, TickerMetadata};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use worker::kv::KvStore;

const KEY_PREFIX: &str = "bars:";
/// Edge PoP cache TTL (6 hours) for live `bars:<SYMBOL>` KV reads (cuts central KV read latency).
const KV_BARS_EDGE_CACHE_TTL_SECS: u64 = 6 * 60 * 60;
/// Edge PoP cache TTL (7 days) for immutable `bars:IDX-*` historical index backfill series.
const KV_INDEX_EDGE_CACHE_TTL_SECS: u64 = 7 * 24 * 60 * 60;
/// Short-lived in-isolate negative-cache TTL (10 minutes) for missing symbols (zero KV writes!).
const NEGATIVE_CACHE_TTL_SECS: u64 = 10 * 60;
/// In-isolate parsed `PriceSeries` LRU cache TTL (6 hours) so parameter tweaks never re-read KV.
pub(crate) const SERIES_MEMORY_CACHE_TTL_SECS: u64 = 6 * 60 * 60;
/// Hard entry cap for the in-isolate parsed `PriceSeries` LRU cache.
pub(crate) const MAX_SERIES_CACHE_ENTRIES: usize = 64;
/// Hard byte budget (24 MiB) for the in-isolate parsed `PriceSeries` LRU cache.
pub(crate) const MAX_SERIES_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// Max negative-cache entries tracked per isolate.
const MAX_NEGATIVE_CACHE_ENTRIES: usize = 256;
/// Expiration TTL for in-isolate `/api/backtest` JSON responses (15 minutes).
pub(crate) const BACKTEST_MEMORY_CACHE_TTL_SECS: u64 = 15 * 60;
/// Hard entry cap for the in-isolate `/api/backtest` cache to keep memory well below 128 MiB.
pub(crate) const MAX_BACKTEST_CACHE_ENTRIES: usize = 32;
/// Hard total byte cap (8 MiB) for the in-isolate `/api/backtest` cache.
pub(crate) const MAX_BACKTEST_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum single cached response size (2 MiB); larger responses are served uncached.
pub(crate) const MAX_BACKTEST_CACHE_ENTRY_BYTES: usize = 2 * 1024 * 1024;

/// Backward-compatible KV serialization format for `Vec<DailyBar>`:
/// - Reads BOTH legacy verbose object arrays (`[{"date":...,"close":...,"adj_close":...}]`)
///   and compact tuple arrays (`[["2024-01-02",100.0,100.0], ...]`).
/// - Writes compact tuple arrays (~55% smaller KV blobs and faster WASM JSON parsing).
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredBarsPayload {
    Compact(Vec<(String, f64, f64)>),
    Legacy(Vec<DailyBar>),
}

fn serialize_compact_bars(bars: &[DailyBar]) -> Result<String, serde_json::Error> {
    let tuples: Vec<(&str, f64, f64)> = bars
        .iter()
        .map(|b| (b.date.as_str(), b.close, b.adj_close))
        .collect();
    serde_json::to_string(&tuples)
}

fn deserialize_stored_bars(raw_json: &str) -> Result<Vec<DailyBar>, serde_json::Error> {
    match serde_json::from_str::<StoredBarsPayload>(raw_json)? {
        StoredBarsPayload::Compact(tuples) => Ok(tuples
            .into_iter()
            .map(|(date, close, adj_close)| DailyBar {
                date,
                close,
                adj_close,
            })
            .collect()),
        StoredBarsPayload::Legacy(bars) => Ok(bars),
    }
}

/// Cache lookup outcome for a cached HTTP JSON payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CacheStatus {
    Hit,
    Miss,
}

impl CacheStatus {
    /// Canonical `X-Cache` response header value.
    #[must_use]
    pub(crate) const fn as_header_value(self) -> &'static str {
        match self {
            Self::Hit => "HIT",
            Self::Miss => "MISS",
        }
    }
}

/// Result of a cache-aside JSON lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub(crate) struct CachedJson {
    pub(crate) body: String,
    pub(crate) status: CacheStatus,
}

/// Port for reading and writing pre-serialized JSON response payloads by key.
pub(crate) trait JsonResponseCache {
    /// Reads a cached raw JSON string for `key`, returning `Ok(None)` on a cache miss.
    fn get_json(&self, key: &str) -> impl Future<Output = Result<Option<String>, MarketDataError>>;

    /// Stores a raw JSON string under `key` with an expiration TTL in seconds.
    fn put_json(
        &self,
        key: &str,
        json: &str,
        ttl_secs: u64,
    ) -> impl Future<Output = Result<(), MarketDataError>>;
}

/// Executes a cache-aside lookup for a pre-serialized JSON payload, degrading gracefully on
/// cache read/write errors while never caching compute failures.
///
/// # Errors
///
/// Propagates any error returned by `compute` on a cache miss.
pub(crate) async fn load_or_compute_json<C, E, F, Fut>(
    cache: &C,
    key: &str,
    ttl_secs: u64,
    compute: F,
) -> Result<CachedJson, E>
where
    C: JsonResponseCache,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String, E>>,
{
    if let Ok(Some(body)) = cache.get_json(key).await
        && !body.is_empty()
    {
        return Ok(CachedJson {
            body,
            status: CacheStatus::Hit,
        });
    }

    let body = compute().await?;
    let _ = cache.put_json(key, &body, ttl_secs).await;

    Ok(CachedJson {
        body,
        status: CacheStatus::Miss,
    })
}

/// Persistent [`DataStore`] backed by a Cloudflare Workers KV namespace (`MARKET_CACHE`).
///
/// Daily bar histories are stored permanently (no 30-day expiration cliff) and updated append-only
/// via tail refreshes. Negative-cache tombstones are intentionally NOT written to KV (they live
/// in-isolate in [`MemoryCachedDataStore`]) so bogus tickers can never exhaust KV write quotas.
pub struct CloudflareKvDataStore {
    kv: KvStore,
}

impl CloudflareKvDataStore {
    /// Wraps a Cloudflare [`KvStore`] binding.
    #[must_use]
    pub const fn new(kv: KvStore) -> Self {
        Self { kv }
    }

    fn key_for(symbol: &str) -> String {
        format!("{KEY_PREFIX}{symbol}")
    }

    fn edge_cache_ttl_for(symbol: &str) -> u64 {
        if symbol.starts_with("IDX-") {
            KV_INDEX_EDGE_CACHE_TTL_SECS
        } else {
            KV_BARS_EDGE_CACHE_TTL_SECS
        }
    }

    async fn put_permanent(
        &self,
        key: &str,
        value: String,
        label: &str,
        metadata: TickerMetadata,
    ) -> Result<(), MarketDataError> {
        self.kv
            .put(key, value)
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {label}: {e}")))?
            .metadata(metadata)
            .map_err(|e| {
                MarketDataError::Store(format!("KV metadata serialization failed for {label}: {e}"))
            })?
            .execute()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV put execute failed for {label}: {e}")))
    }
}

impl DataStore for CloudflareKvDataStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        let key = Self::key_for(symbol);
        let (val_opt, meta_opt) = self
            .kv
            .get(&key)
            .cache_ttl(Self::edge_cache_ttl_for(symbol))
            .text_with_metadata::<TickerMetadata>()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV get failed for {symbol}: {e}")))?;

        let (Some(raw_json), Some(metadata)) = (val_opt, meta_opt) else {
            return Ok(None);
        };

        let bars = deserialize_stored_bars(&raw_json).map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to deserialize cached bars for {symbol}: {e}"
            ))
        })?;
        Ok(Some(PriceSeries {
            bars,
            metadata,
            dividends: Vec::new(),
            splits: Vec::new(),
        }))
    }

    async fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> Result<TickerMetadata, MarketDataError> {
        let symbol = series.metadata.symbol.as_str();
        let metadata = TickerMetadata::from_bars(
            symbol,
            series.metadata.name.clone(),
            series.metadata.currency.clone(),
            &series.bars,
            synced_at,
        )
        .with_coingecko_id(series.metadata.coingecko_id.clone());

        let payload = serialize_compact_bars(&series.bars).map_err(|e| {
            MarketDataError::Store(format!("Failed to serialize bars for {symbol}: {e}"))
        })?;

        self.put_permanent(&Self::key_for(symbol), payload, symbol, metadata.clone())
            .await?;

        Ok(metadata)
    }

    async fn is_missing(&self, _symbol: &str) -> Result<bool, MarketDataError> {
        // Negative-cache markers live in-isolate inside `MemoryCachedDataStore`, never in KV.
        Ok(false)
    }

    async fn mark_missing(&self, _symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
        // Never burn KV write quota on nonexistent/bogus ticker lookups.
        Ok(())
    }
}

struct MemoryCacheEntry {
    body: String,
    expires_at_secs: i64,
}

struct MemoryCacheState {
    entries: HashMap<String, MemoryCacheEntry>,
    order: VecDeque<String>,
    total_bytes: usize,
    #[cfg(test)]
    lookups: usize,
    #[cfg(test)]
    hits: usize,
}

/// Bounded, TTL-expiring in-memory JSON response cache safe for single-threaded Worker isolates.
pub(crate) struct BoundedMemoryCache {
    state: RefCell<MemoryCacheState>,
    max_entries: usize,
    max_bytes: usize,
    max_entry_bytes: usize,
}

impl BoundedMemoryCache {
    /// Creates an empty bounded in-memory cache with explicit entry and byte limits.
    #[must_use]
    pub(crate) fn new(max_entries: usize, max_bytes: usize, max_entry_bytes: usize) -> Self {
        Self {
            state: RefCell::new(MemoryCacheState {
                entries: HashMap::new(),
                order: VecDeque::new(),
                total_bytes: 0,
                #[cfg(test)]
                lookups: 0,
                #[cfg(test)]
                hits: 0,
            }),
            max_entries,
            max_bytes,
            max_entry_bytes,
        }
    }

    /// Returns a clock-bound view implementing [`JsonResponseCache`] at `now_unix_secs`.
    #[must_use]
    pub(crate) const fn at(&self, now_unix_secs: i64) -> MemoryCacheView<'_> {
        MemoryCacheView {
            cache: self,
            now_unix_secs,
        }
    }

    #[cfg(test)]
    pub(crate) fn lookups(&self) -> usize {
        self.state.borrow().lookups
    }

    #[cfg(test)]
    pub(crate) fn hits(&self) -> usize {
        self.state.borrow().hits
    }

    #[cfg(test)]
    pub(crate) fn total_bytes(&self) -> usize {
        self.state.borrow().total_bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.state.borrow().entries.len()
    }

    fn get(&self, key: &str, now_unix_secs: i64) -> Option<String> {
        let mut state = self.state.borrow_mut();
        #[cfg(test)]
        {
            state.lookups = state.lookups.saturating_add(1);
        }

        let is_expired = state
            .entries
            .get(key)
            .is_some_and(|entry| now_unix_secs >= entry.expires_at_secs);
        if is_expired {
            if let Some(removed) = state.entries.remove(key) {
                state.total_bytes = state
                    .total_bytes
                    .saturating_sub(key.len().saturating_add(removed.body.len()));
            }
            state.order.retain(|existing| existing != key);
            return None;
        }

        let body = state.entries.get(key).map(|entry| entry.body.clone());
        if body.is_some() {
            // Refresh LRU recency on hit so hot entries stay resident.
            state.order.retain(|existing| existing != key);
            state.order.push_back(key.to_string());
            #[cfg(test)]
            {
                state.hits = state.hits.saturating_add(1);
            }
        }
        body
    }

    fn put(&self, key: &str, json: &str, ttl_secs: u64, now_unix_secs: i64) {
        let entry_bytes = key.len().saturating_add(json.len());
        if json.is_empty()
            || ttl_secs == 0
            || self.max_entries == 0
            || entry_bytes > self.max_entry_bytes
            || entry_bytes > self.max_bytes
        {
            return;
        }

        let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
        let expires_at_secs = now_unix_secs.saturating_add(ttl_i64);
        let mut state = self.state.borrow_mut();

        if let Some(existing) = state.entries.remove(key) {
            state.total_bytes = state
                .total_bytes
                .saturating_sub(key.len().saturating_add(existing.body.len()));
            state.order.retain(|k| k != key);
        }

        while state.entries.len() >= self.max_entries
            || state.total_bytes.saturating_add(entry_bytes) > self.max_bytes
        {
            let Some(oldest_key) = state.order.pop_front() else {
                break;
            };
            if let Some(removed) = state.entries.remove(&oldest_key) {
                state.total_bytes = state
                    .total_bytes
                    .saturating_sub(oldest_key.len().saturating_add(removed.body.len()));
            }
        }

        let owned_key = key.to_string();
        state.order.push_back(owned_key.clone());
        state.entries.insert(
            owned_key,
            MemoryCacheEntry {
                body: json.to_string(),
                expires_at_secs,
            },
        );
        state.total_bytes = state.total_bytes.saturating_add(entry_bytes);
    }
}

/// Borrowed view of [`BoundedMemoryCache`] pinned to a request timestamp.
pub(crate) struct MemoryCacheView<'a> {
    cache: &'a BoundedMemoryCache,
    now_unix_secs: i64,
}

impl JsonResponseCache for MemoryCacheView<'_> {
    async fn get_json(&self, key: &str) -> Result<Option<String>, MarketDataError> {
        Ok(self.cache.get(key, self.now_unix_secs))
    }

    async fn put_json(&self, key: &str, json: &str, ttl_secs: u64) -> Result<(), MarketDataError> {
        self.cache.put(key, json, ttl_secs, self.now_unix_secs);
        Ok(())
    }
}

struct SeriesCacheEntry {
    series: PriceSeries,
    approx_bytes: usize,
    expires_at_secs: i64,
}

struct SeriesCacheState {
    entries: HashMap<String, SeriesCacheEntry>,
    order: VecDeque<String>,
    total_bytes: usize,
    missing_until: HashMap<String, i64>,
}

fn estimate_series_bytes(symbol: &str, series: &PriceSeries) -> usize {
    // Each DailyBar holds a 10-byte heap String (~34 bytes) + 2 f64s (16 bytes) ≈ 64 bytes.
    symbol
        .len()
        .saturating_add(256)
        .saturating_add(series.bars.len().saturating_mul(64))
}

/// Bounded in-isolate LRU cache of parsed [`PriceSeries`] + short-lived negative cache.
///
/// Serves warm parameter/weight/strategy tweaks directly from isolate RAM with zero KV reads and
/// zero JSON deserialization, while keeping negative-cache markers completely out of KV.
pub(crate) struct BoundedSeriesCache {
    state: RefCell<SeriesCacheState>,
    max_entries: usize,
    max_bytes: usize,
    ttl_secs: u64,
}

impl BoundedSeriesCache {
    #[must_use]
    pub(crate) fn new(max_entries: usize, max_bytes: usize, ttl_secs: u64) -> Self {
        Self {
            state: RefCell::new(SeriesCacheState {
                entries: HashMap::new(),
                order: VecDeque::new(),
                total_bytes: 0,
                missing_until: HashMap::new(),
            }),
            max_entries,
            max_bytes,
            ttl_secs,
        }
    }

    fn get(&self, symbol: &str, now_unix_secs: i64) -> Option<PriceSeries> {
        let mut state = self.state.borrow_mut();
        let expired = state
            .entries
            .get(symbol)
            .is_some_and(|e| now_unix_secs >= e.expires_at_secs);
        if expired {
            if let Some(removed) = state.entries.remove(symbol) {
                state.total_bytes = state.total_bytes.saturating_sub(removed.approx_bytes);
            }
            state.order.retain(|k| k != symbol);
            return None;
        }
        let series = state.entries.get(symbol).map(|e| e.series.clone());
        if series.is_some() {
            state.order.retain(|k| k != symbol);
            state.order.push_back(symbol.to_string());
        }
        series
    }

    fn put(&self, symbol: &str, series: PriceSeries, now_unix_secs: i64) {
        let approx_bytes = estimate_series_bytes(symbol, &series);
        if self.max_entries == 0 || approx_bytes > self.max_bytes {
            return;
        }
        let ttl_i64 = i64::try_from(self.ttl_secs).unwrap_or(i64::MAX);
        let expires_at_secs = now_unix_secs.saturating_add(ttl_i64);
        let mut state = self.state.borrow_mut();
        state.missing_until.remove(symbol);

        if let Some(existing) = state.entries.remove(symbol) {
            state.total_bytes = state.total_bytes.saturating_sub(existing.approx_bytes);
            state.order.retain(|k| k != symbol);
        }

        while state.entries.len() >= self.max_entries
            || state.total_bytes.saturating_add(approx_bytes) > self.max_bytes
        {
            let Some(oldest) = state.order.pop_front() else {
                break;
            };
            if let Some(removed) = state.entries.remove(&oldest) {
                state.total_bytes = state.total_bytes.saturating_sub(removed.approx_bytes);
            }
        }

        let owned = symbol.to_string();
        state.order.push_back(owned.clone());
        state.entries.insert(
            owned,
            SeriesCacheEntry {
                series,
                approx_bytes,
                expires_at_secs,
            },
        );
        state.total_bytes = state.total_bytes.saturating_add(approx_bytes);
    }

    fn is_missing(&self, symbol: &str, now_unix_secs: i64) -> bool {
        let mut state = self.state.borrow_mut();
        if let Some(&until) = state.missing_until.get(symbol) {
            if now_unix_secs < until {
                return true;
            }
            state.missing_until.remove(symbol);
        }
        false
    }

    fn mark_missing(&self, symbol: &str, now_unix_secs: i64) {
        let mut state = self.state.borrow_mut();
        if state.missing_until.len() >= MAX_NEGATIVE_CACHE_ENTRIES {
            state
                .missing_until
                .retain(|_, &mut exp| now_unix_secs < exp);
            if state.missing_until.len() >= MAX_NEGATIVE_CACHE_ENTRIES
                && let Some(any_key) = state.missing_until.keys().next().cloned()
            {
                state.missing_until.remove(&any_key);
            }
        }
        let ttl = i64::try_from(NEGATIVE_CACHE_TTL_SECS).unwrap_or(600);
        state
            .missing_until
            .insert(symbol.to_string(), now_unix_secs.saturating_add(ttl));
    }
}

/// Tier-1 in-isolate LRU wrapper around a persistent [`DataStore`] (e.g. [`CloudflareKvDataStore`]).
pub(crate) struct MemoryCachedDataStore<'a, S> {
    inner: S,
    cache: &'a BoundedSeriesCache,
    now_unix_secs: i64,
}

impl<'a, S> MemoryCachedDataStore<'a, S> {
    #[must_use]
    pub(crate) const fn new(inner: S, cache: &'a BoundedSeriesCache, now_unix_secs: i64) -> Self {
        Self {
            inner,
            cache,
            now_unix_secs,
        }
    }
}

impl<S: DataStore> DataStore for MemoryCachedDataStore<'_, S> {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        if let Some(hit) = self.cache.get(symbol, self.now_unix_secs) {
            return Ok(Some(hit));
        }
        let loaded = self.inner.ticker(symbol).await?;
        if let Some(ref series) = loaded {
            self.cache.put(symbol, series.clone(), self.now_unix_secs);
        }
        Ok(loaded)
    }

    async fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> Result<TickerMetadata, MarketDataError> {
        let metadata = self.inner.save_ticker(series, synced_at).await?;
        self.cache.put(
            &metadata.symbol,
            PriceSeries {
                metadata: metadata.clone(),
                ..series.clone()
            },
            self.now_unix_secs,
        );
        Ok(metadata)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        Ok(self.cache.is_missing(symbol, self.now_unix_secs))
    }

    async fn mark_missing(&self, symbol: &str, synced_at: i64) -> Result<(), MarketDataError> {
        self.cache.mark_missing(symbol, synced_at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::block_on;
    use std::cell::Cell;

    struct FailingJsonCache {
        fail_reads: bool,
        fail_writes: bool,
    }

    impl JsonResponseCache for FailingJsonCache {
        async fn get_json(&self, _key: &str) -> Result<Option<String>, MarketDataError> {
            if self.fail_reads {
                return Err(MarketDataError::Store("simulated read failure".into()));
            }
            Ok(None)
        }

        async fn put_json(
            &self,
            _key: &str,
            _json: &str,
            _ttl_secs: u64,
        ) -> Result<(), MarketDataError> {
            if self.fail_writes {
                return Err(MarketDataError::Store("simulated write failure".into()));
            }
            Ok(())
        }
    }

    #[test]
    fn load_or_compute_json_degrades_gracefully_on_cache_errors_and_never_caches_compute_errors() {
        let read_fail = FailingJsonCache {
            fail_reads: true,
            fail_writes: false,
        };
        let res = block_on(load_or_compute_json(&read_fail, "k", 60, || async {
            Ok::<String, &'static str>(r#"{"ok":true}"#.to_string())
        }))
        .expect("read error must fail open");
        assert_eq!(res.status, CacheStatus::Miss);
        assert_eq!(res.body, r#"{"ok":true}"#);

        let write_fail = FailingJsonCache {
            fail_reads: false,
            fail_writes: true,
        };
        let res = block_on(load_or_compute_json(&write_fail, "k", 60, || async {
            Ok::<String, &'static str>(r#"{"ok":true}"#.to_string())
        }))
        .expect("write error must still return computed payload");
        assert_eq!(res.status, CacheStatus::Miss);
        assert_eq!(res.body, r#"{"ok":true}"#);

        let cache = BoundedMemoryCache::new(4, 1024, 512);
        let calls = Cell::new(0usize);
        let err = block_on(load_or_compute_json(
            &cache.at(1_700_000_000),
            "err-key",
            60,
            || async {
                calls.set(calls.get() + 1);
                Err::<String, &'static str>("upstream unavailable")
            },
        ))
        .expect_err("compute error must propagate");
        assert_eq!(err, "upstream unavailable");
        assert_eq!(calls.get(), 1);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn bounded_memory_cache_expires_entries_after_ttl() {
        let cache = BoundedMemoryCache::new(4, 1024, 512);
        let t0 = 1_700_000_000;

        block_on(cache.at(t0).put_json("k1", r#"{"v":1}"#, 60)).expect("put should succeed");
        assert_eq!(
            block_on(cache.at(t0 + 59).get_json("k1")).expect("get should succeed"),
            Some(r#"{"v":1}"#.to_string())
        );
        assert_eq!(cache.hits(), 1);

        assert_eq!(
            block_on(cache.at(t0 + 60).get_json("k1")).expect("expired get should succeed"),
            None
        );
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn bounded_memory_cache_evicts_lru_entries_when_caps_exceeded() {
        let cache = BoundedMemoryCache::new(2, 24, 12);
        let t0 = 1_700_000_000;

        // Oversized single entry (key + body > 12 bytes) is skipped cleanly.
        block_on(cache.at(t0).put_json("big", "1234567890123", 60)).expect("put should succeed");
        assert_eq!(cache.len(), 0);

        // Two 11-byte entries (1-byte key + 10-byte body) fill the 2-entry / 24-byte cap.
        block_on(cache.at(t0).put_json("a", "0123456789", 60)).expect("put a");
        block_on(cache.at(t0).put_json("b", "abcdefghij", 60)).expect("put b");
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 22);

        // Touching "a" promotes it to most-recently-used so inserting "c" evicts "b" (LRU).
        assert_eq!(
            block_on(cache.at(t0).get_json("a")).expect("get a"),
            Some("0123456789".to_string())
        );
        block_on(cache.at(t0).put_json("c", "klmnopqrst", 60)).expect("put c");
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 22);
        assert_eq!(block_on(cache.at(t0).get_json("b")).expect("get b"), None);
        assert_eq!(
            block_on(cache.at(t0).get_json("a")).expect("get a"),
            Some("0123456789".to_string())
        );
        assert_eq!(
            block_on(cache.at(t0).get_json("c")).expect("get c"),
            Some("klmnopqrst".to_string())
        );
    }

    #[test]
    fn compact_kv_bars_roundtrip_and_deserializes_legacy_object_json() {
        let bars = vec![
            DailyBar {
                date: "2024-01-02".to_string(),
                close: 100.0,
                adj_close: 98.5,
            },
            DailyBar {
                date: "2024-01-03".to_string(),
                close: 101.25,
                adj_close: 99.75,
            },
        ];
        let compact = serialize_compact_bars(&bars).expect("serialize compact");
        let legacy = serde_json::to_string(&bars).expect("serialize legacy");
        assert!(
            compact.len() < legacy.len(),
            "compact tuple JSON should be significantly smaller than legacy object JSON"
        );
        assert_eq!(deserialize_stored_bars(&compact).unwrap(), bars);
        assert_eq!(deserialize_stored_bars(&legacy).unwrap(), bars);
    }

    #[test]
    fn memory_cached_data_store_serves_warm_hits_and_negative_cache_without_touching_inner_store() {
        struct CountingInnerStore {
            reads: Cell<usize>,
            writes: Cell<usize>,
            missing_writes: Cell<usize>,
            series: PriceSeries,
        }

        impl DataStore for CountingInnerStore {
            async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
                self.reads.set(self.reads.get() + 1);
                Ok((symbol == "VTI").then(|| self.series.clone()))
            }

            async fn save_ticker(
                &self,
                series: &PriceSeries,
                synced_at: i64,
            ) -> Result<TickerMetadata, MarketDataError> {
                self.writes.set(self.writes.get() + 1);
                Ok(TickerMetadata::from_bars(
                    &series.metadata.symbol,
                    series.metadata.name.clone(),
                    series.metadata.currency.clone(),
                    &series.bars,
                    synced_at,
                )
                .with_coingecko_id(series.metadata.coingecko_id.clone()))
            }

            async fn is_missing(&self, _symbol: &str) -> Result<bool, MarketDataError> {
                Ok(false)
            }

            async fn mark_missing(
                &self,
                _symbol: &str,
                _synced_at: i64,
            ) -> Result<(), MarketDataError> {
                self.missing_writes.set(self.missing_writes.get() + 1);
                Ok(())
            }
        }

        let sample = PriceSeries::new(
            "VTI",
            Some("Vanguard Total Stock Market ETF".to_string()),
            Some("USD".to_string()),
            vec![
                DailyBar {
                    date: "2024-01-02".to_string(),
                    close: 240.0,
                    adj_close: 240.0,
                },
                DailyBar {
                    date: "2024-01-03".to_string(),
                    close: 242.0,
                    adj_close: 242.0,
                },
            ],
            1_704_326_400,
        );
        let inner = CountingInnerStore {
            reads: Cell::new(0),
            writes: Cell::new(0),
            missing_writes: Cell::new(0),
            series: sample,
        };
        let series_cache = BoundedSeriesCache::new(16, 1024 * 1024, 3600);
        let store = MemoryCachedDataStore::new(inner, &series_cache, 1_704_326_500);

        // First read hits inner store (KV); second read hits isolate RAM with 0 KV reads.
        let first = block_on(store.ticker("VTI")).unwrap().unwrap();
        assert_eq!(first.bars.len(), 2);
        assert_eq!(store.inner.reads.get(), 1);

        let second = block_on(store.ticker("VTI")).unwrap().unwrap();
        assert_eq!(second.bars.len(), 2);
        assert_eq!(store.inner.reads.get(), 1);

        // Negative-cache marking stays purely in-isolate (zero inner KV writes!).
        block_on(store.mark_missing("BOGUS", 1_704_326_500)).unwrap();
        assert!(block_on(store.is_missing("BOGUS")).unwrap());
        assert_eq!(store.inner.missing_writes.get(), 0);
    }
}
