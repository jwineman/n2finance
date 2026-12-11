//! Cloudflare KV implementation of [`backtester_core::market_data::DataStore`].

use backtester_core::error::MarketDataError;
use backtester_core::market_data::DataStore;
use backtester_core::models::{DailyBar, PriceSeries, TickerMetadata};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use worker::kv::KvStore;

const KEY_PREFIX: &str = "bars:";
const MISSING_KEY_PREFIX: &str = "missing:";
const BENCHMARKS_KEY_PREFIX: &str = "benchmarks:v1:";
/// Expiration TTL for dynamically fetched ticker series (30 days) so arbitrary caller-requested
/// symbols cannot accumulate permanently in `MARKET_CACHE`.
const TICKER_CACHE_TTL_SECS: u64 = 30 * 24 * 60 * 60;
/// Short-lived negative-cache TTL (10 minutes) for missing/unusable symbols to prevent replaying
/// upstream Yahoo Finance fetches and cache-miss logs on nonexistent tickers.
const NEGATIVE_CACHE_TTL_SECS: u64 = 10 * 60;
/// Expiration TTL for the pre-serialized `/api/benchmarks` JSON payload (6 hours).
pub(crate) const BENCHMARKS_CACHE_TTL_SECS: u64 = 6 * 60 * 60;
/// Expiration TTL for in-isolate `/api/backtest` JSON responses (15 minutes).
pub(crate) const BACKTEST_MEMORY_CACHE_TTL_SECS: u64 = 15 * 60;
/// Hard entry cap for the in-isolate `/api/backtest` cache to keep memory well below 128 MiB.
pub(crate) const MAX_BACKTEST_CACHE_ENTRIES: usize = 32;
/// Hard total byte cap (8 MiB) for the in-isolate `/api/backtest` cache.
pub(crate) const MAX_BACKTEST_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum single cached response size (2 MiB); larger responses are served uncached.
pub(crate) const MAX_BACKTEST_CACHE_ENTRY_BYTES: usize = 2 * 1024 * 1024;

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

/// Result of a cache-aside JSON lookup, carrying any non-fatal cache I/O warning.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub(crate) struct CachedJson {
    pub(crate) body: String,
    pub(crate) status: CacheStatus,
    pub(crate) warning: Option<String>,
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

/// Builds a versioned, self-invalidating KV key for `/api/benchmarks` from its canonical tickers.
#[must_use]
pub(crate) fn benchmarks_cache_key(benchmark_tickers: &[&str], risk_free_ticker: &str) -> String {
    format!(
        "{BENCHMARKS_KEY_PREFIX}{}:{risk_free_ticker}",
        benchmark_tickers.join(",")
    )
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
    let mut warning: Option<String> = None;
    match cache.get_json(key).await {
        Ok(Some(body)) if !body.is_empty() => {
            return Ok(CachedJson {
                body,
                status: CacheStatus::Hit,
                warning: None,
            });
        }
        Ok(_) => {}
        Err(err) => {
            warning = Some(format!("Cache read failed for {key}: {err}"));
        }
    }

    let body = compute().await?;
    if let Err(err) = cache.put_json(key, &body, ttl_secs).await {
        let write_msg = format!("Cache write failed for {key}: {err}");
        warning = Some(match warning {
            Some(prev) => format!("{prev}; {write_msg}"),
            None => write_msg,
        });
    }

    Ok(CachedJson {
        body,
        status: CacheStatus::Miss,
        warning,
    })
}

/// Persistent [`DataStore`] backed by a Cloudflare Workers KV namespace (`MARKET_CACHE`).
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

    fn missing_key_for(symbol: &str) -> String {
        format!("{MISSING_KEY_PREFIX}{symbol}")
    }
}

impl DataStore for CloudflareKvDataStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        let key = Self::key_for(symbol);
        let (val_opt, meta_opt) = self
            .kv
            .get(&key)
            .text_with_metadata::<TickerMetadata>()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV get failed for {symbol}: {e}")))?;

        let (Some(raw_json), Some(metadata)) = (val_opt, meta_opt) else {
            return Ok(None);
        };

        let bars: Vec<DailyBar> = serde_json::from_str(&raw_json).map_err(|e| {
            MarketDataError::Store(format!(
                "Failed to deserialize cached bars for {symbol}: {e}"
            ))
        })?;
        Ok(Some(PriceSeries { bars, metadata }))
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
        );

        let payload = serde_json::to_string(&series.bars).map_err(|e| {
            MarketDataError::Store(format!("Failed to serialize bars for {symbol}: {e}"))
        })?;

        self.kv
            .put(&Self::key_for(symbol), payload)
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {symbol}: {e}")))?
            .metadata(metadata.clone())
            .map_err(|e| {
                MarketDataError::Store(format!(
                    "KV metadata serialization failed for {symbol}: {e}"
                ))
            })?
            .expiration_ttl(TICKER_CACHE_TTL_SECS)
            .execute()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV put execute failed for {symbol}: {e}"))
            })?;

        Ok(metadata)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        let marker = self
            .kv
            .get(&Self::missing_key_for(symbol))
            .text()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV negative-cache get failed for {symbol}: {e}"))
            })?;
        Ok(marker.is_some())
    }

    async fn mark_missing(&self, symbol: &str, synced_at: i64) -> Result<(), MarketDataError> {
        self.kv
            .put(&Self::missing_key_for(symbol), synced_at.to_string())
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {symbol}: {e}")))?
            .expiration_ttl(NEGATIVE_CACHE_TTL_SECS)
            .execute()
            .await
            .map_err(|e| {
                MarketDataError::Store(format!("KV put execute failed for {symbol}: {e}"))
            })?;
        Ok(())
    }
}

impl JsonResponseCache for CloudflareKvDataStore {
    async fn get_json(&self, key: &str) -> Result<Option<String>, MarketDataError> {
        self.kv
            .get(key)
            .text()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV get failed for {key}: {e}")))
    }

    async fn put_json(&self, key: &str, json: &str, ttl_secs: u64) -> Result<(), MarketDataError> {
        self.kv
            .put(key, json)
            .map_err(|e| MarketDataError::Store(format!("KV put init failed for {key}: {e}")))?
            .expiration_ttl(ttl_secs)
            .execute()
            .await
            .map_err(|e| MarketDataError::Store(format!("KV put execute failed for {key}: {e}")))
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
                state.total_bytes = state.total_bytes.saturating_sub(removed.body.len());
            }
            state.order.retain(|existing| existing != key);
            return None;
        }

        let body = state.entries.get(key).map(|entry| entry.body.clone());
        #[cfg(test)]
        if body.is_some() {
            state.hits = state.hits.saturating_add(1);
        }
        body
    }

    fn put(&self, key: &str, json: &str, ttl_secs: u64, now_unix_secs: i64) {
        let entry_bytes = json.len();
        if entry_bytes == 0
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
            state.total_bytes = state.total_bytes.saturating_sub(existing.body.len());
            state.order.retain(|k| k != key);
        }

        while state.entries.len() >= self.max_entries
            || state.total_bytes.saturating_add(entry_bytes) > self.max_bytes
        {
            let Some(oldest_key) = state.order.pop_front() else {
                break;
            };
            if let Some(removed) = state.entries.remove(&oldest_key) {
                state.total_bytes = state.total_bytes.saturating_sub(removed.body.len());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = pin!(future);
        loop {
            if let Poll::Ready(output) = fut.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    struct InMemoryJsonCache {
        entries: RefCell<HashMap<String, (String, u64)>>,
        fail_reads: bool,
        fail_writes: bool,
    }

    impl InMemoryJsonCache {
        fn empty() -> Self {
            Self {
                entries: RefCell::new(HashMap::new()),
                fail_reads: false,
                fail_writes: false,
            }
        }

        fn with_entry(key: &str, json: &str, ttl_secs: u64) -> Self {
            let cache = Self::empty();
            cache
                .entries
                .borrow_mut()
                .insert(key.to_string(), (json.to_string(), ttl_secs));
            cache
        }
    }

    impl JsonResponseCache for InMemoryJsonCache {
        async fn get_json(&self, key: &str) -> Result<Option<String>, MarketDataError> {
            if self.fail_reads {
                return Err(MarketDataError::Store("simulated KV read failure".into()));
            }
            Ok(self.entries.borrow().get(key).map(|(val, _)| val.clone()))
        }

        async fn put_json(
            &self,
            key: &str,
            json: &str,
            ttl_secs: u64,
        ) -> Result<(), MarketDataError> {
            if self.fail_writes {
                return Err(MarketDataError::Store("simulated KV write failure".into()));
            }
            self.entries
                .borrow_mut()
                .insert(key.to_string(), (json.to_string(), ttl_secs));
            Ok(())
        }
    }

    #[test]
    fn benchmarks_cache_key_encodes_tickers_and_risk_free_symbol() {
        let key = benchmarks_cache_key(&["VT", "AOR", "SPY", "QQQ"], "^IRX");
        assert_eq!(key, "benchmarks:v1:VT,AOR,SPY,QQQ:^IRX");

        let changed_benchmarks = benchmarks_cache_key(&["VT", "SPY"], "^IRX");
        assert_ne!(key, changed_benchmarks);

        let changed_rf = benchmarks_cache_key(&["VT", "AOR", "SPY", "QQQ"], "^TNX");
        assert_ne!(key, changed_rf);
    }

    #[test]
    fn benchmarks_cache_hit_returns_stored_json_without_recomputing() {
        let key = "benchmarks:v1:VT,AOR,SPY,QQQ:^IRX";
        let cached_payload = r#"{"benchmarks":[{"ticker":"VT"}]}"#;
        let cache = InMemoryJsonCache::with_entry(key, cached_payload, BENCHMARKS_CACHE_TTL_SECS);
        let compute_calls = Cell::new(0usize);

        let result = block_on(load_or_compute_json(
            &cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async {
                compute_calls.set(compute_calls.get() + 1);
                Ok::<String, &'static str>(r#"{"recomputed":true}"#.to_string())
            },
        ));

        let outcome = result.expect("cache hit should succeed");
        assert_eq!(outcome.status, CacheStatus::Hit);
        assert_eq!(outcome.body, cached_payload);
        assert_eq!(outcome.warning, None);
        assert_eq!(
            compute_calls.get(),
            0,
            "compute closure must not run on cache hit"
        );
    }

    #[test]
    fn benchmarks_cache_miss_computes_persists_with_ttl_and_serves_subsequent_hit() {
        let key = "benchmarks:v1:VT,AOR,SPY,QQQ:^IRX";
        let cache = InMemoryJsonCache::empty();
        let compute_calls = Cell::new(0usize);

        let first = block_on(load_or_compute_json(
            &cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async {
                compute_calls.set(compute_calls.get() + 1);
                Ok::<String, &'static str>(r#"{"benchmarks":[{"ticker":"VT"}]}"#.to_string())
            },
        ))
        .expect("first miss should compute and succeed");

        assert_eq!(first.status, CacheStatus::Miss);
        assert_eq!(first.body, r#"{"benchmarks":[{"ticker":"VT"}]}"#);
        assert_eq!(first.warning, None);
        assert_eq!(compute_calls.get(), 1);
        assert_eq!(
            cache.entries.borrow().get(key),
            Some(&(
                r#"{"benchmarks":[{"ticker":"VT"}]}"#.to_string(),
                BENCHMARKS_CACHE_TTL_SECS
            ))
        );

        let second = block_on(load_or_compute_json(
            &cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async {
                compute_calls.set(compute_calls.get() + 1);
                Ok::<String, &'static str>(r#"{"benchmarks":[]}"#.to_string())
            },
        ))
        .expect("second call should hit cache");

        assert_eq!(second.status, CacheStatus::Hit);
        assert_eq!(second.body, first.body);
        assert_eq!(compute_calls.get(), 1);
    }

    #[test]
    fn benchmarks_cache_degrades_gracefully_on_read_and_write_errors() {
        let key = "benchmarks:v1:VT,AOR,SPY,QQQ:^IRX";
        let read_fail_cache = InMemoryJsonCache {
            fail_reads: true,
            ..InMemoryJsonCache::empty()
        };

        let read_fallback = block_on(load_or_compute_json(
            &read_fail_cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async { Ok::<String, &'static str>(r#"{"ok":true}"#.to_string()) },
        ))
        .expect("read error must fail open to compute");

        assert_eq!(read_fallback.status, CacheStatus::Miss);
        assert_eq!(read_fallback.body, r#"{"ok":true}"#);
        assert!(
            read_fallback
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("simulated KV read failure")),
            "expected read error warning, got {:?}",
            read_fallback.warning
        );

        let write_fail_cache = InMemoryJsonCache {
            fail_writes: true,
            ..InMemoryJsonCache::empty()
        };

        let write_fallback = block_on(load_or_compute_json(
            &write_fail_cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async { Ok::<String, &'static str>(r#"{"ok":true}"#.to_string()) },
        ))
        .expect("write error must still return computed payload");

        assert_eq!(write_fallback.status, CacheStatus::Miss);
        assert_eq!(write_fallback.body, r#"{"ok":true}"#);
        assert!(
            write_fallback
                .warning
                .as_deref()
                .is_some_and(|w| w.contains("simulated KV write failure")),
            "expected write error warning, got {:?}",
            write_fallback.warning
        );
    }

    #[test]
    fn benchmarks_cache_does_not_cache_compute_errors() {
        let key = "benchmarks:v1:VT,AOR,SPY,QQQ:^IRX";
        let cache = InMemoryJsonCache::empty();

        let err = block_on(load_or_compute_json(
            &cache,
            key,
            BENCHMARKS_CACHE_TTL_SECS,
            || async { Err::<String, &'static str>("upstream unavailable") },
        ))
        .expect_err("compute error must propagate");

        assert_eq!(err, "upstream unavailable");
        assert!(cache.entries.borrow().is_empty());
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
    fn bounded_memory_cache_evicts_oldest_entries_when_caps_exceeded() {
        let cache = BoundedMemoryCache::new(2, 20, 12);
        let t0 = 1_700_000_000;

        // Oversized single entry (> 12 bytes) is skipped cleanly.
        block_on(cache.at(t0).put_json("big", "1234567890123", 60)).expect("put should succeed");
        assert_eq!(cache.len(), 0);

        // Two 10-byte entries fill the 20-byte / 2-entry cap.
        block_on(cache.at(t0).put_json("a", "0123456789", 60)).expect("put a");
        block_on(cache.at(t0).put_json("b", "abcdefghij", 60)).expect("put b");
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 20);

        // Inserting a third entry evicts oldest ("a") and keeps bounds intact.
        block_on(cache.at(t0).put_json("c", "klmnopqrst", 60)).expect("put c");
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 20);
        assert_eq!(block_on(cache.at(t0).get_json("a")).expect("get a"), None);
        assert_eq!(
            block_on(cache.at(t0).get_json("b")).expect("get b"),
            Some("abcdefghij".to_string())
        );
        assert_eq!(
            block_on(cache.at(t0).get_json("c")).expect("get c"),
            Some("klmnopqrst".to_string())
        );
    }
}
