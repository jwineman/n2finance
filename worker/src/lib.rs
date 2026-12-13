//! Cloudflare Workers WASM entrypoint serving `/api/health`, `/api/backtest`,
//! `/api/og-chart.png`, and OG-injected SPA HTML routes.

mod cache;
mod error;
mod http;
mod search;

use crate::cache::{
    BACKTEST_MEMORY_CACHE_TTL_SECS, BoundedMemoryCache, BoundedSeriesCache, CachedJson,
    CloudflareKvDataStore, JsonResponseCache, MAX_BACKTEST_CACHE_BYTES, MAX_BACKTEST_CACHE_ENTRIES,
    MAX_BACKTEST_CACHE_ENTRY_BYTES, MAX_SERIES_CACHE_BYTES, MAX_SERIES_CACHE_ENTRIES,
    MemoryCachedDataStore, SERIES_MEMORY_CACHE_TTL_SECS, load_or_compute_json,
};
use crate::error::ApiError;
use crate::http::WorkerHttpClient;
use crate::search::{
    MAX_SEARCH_CACHE_BYTES, MAX_SEARCH_CACHE_ENTRIES, MAX_SEARCH_CACHE_ENTRY_BYTES,
    SearchResponsePayload, execute_search_with_cache,
};
use backtester_core::backtest::{self, RISK_FREE_RATE_TICKER, RiskFreeSchedule};
use backtester_core::catalog::AssetCatalog;
use backtester_core::market_data::{
    DataStore, FreshnessPolicy, MarketData, PriceApi, PriceFeedRule,
};
use backtester_core::models::{BacktestRequest, RiskFreeRate};
use backtester_core::portfolio::Portfolio;
use backtester_web::og_chart;
use backtester_web::providers::{CompositePriceApi, SearchProvider};
use backtester_web::search::{encode_query_component, normalize_search_query};
use backtester_web::share;
use futures_util::{Stream, StreamExt};
use std::collections::BTreeMap;
use std::rc::Rc;
use worker::{
    Cache, Context, Date, Env, Headers, Request, Response, Result, Router, console_error, event,
};

const KV_BINDING: &str = "MARKET_CACHE";
const ASSETS_BINDING: &str = "ASSETS";
const MAX_BODY_BYTES: usize = 64 * 1024; // 64 KiB
const SPA_ROUTES: &[&str] = &["/", "/backtest", "/backtest/chart", "/backtest/data"];
const HTML_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

thread_local! {
    static SERIES_MEMORY_CACHE: Rc<BoundedSeriesCache> = Rc::new(BoundedSeriesCache::new(
        MAX_SERIES_CACHE_ENTRIES,
        MAX_SERIES_CACHE_BYTES,
        SERIES_MEMORY_CACHE_TTL_SECS,
    ));
    static BACKTEST_MEMORY_CACHE: Rc<BoundedMemoryCache> = Rc::new(BoundedMemoryCache::new(
        MAX_BACKTEST_CACHE_ENTRIES,
        MAX_BACKTEST_CACHE_BYTES,
        MAX_BACKTEST_CACHE_ENTRY_BYTES,
    ));
    static SEARCH_MEMORY_CACHE: Rc<BoundedMemoryCache> = Rc::new(BoundedMemoryCache::new(
        MAX_SEARCH_CACHE_ENTRIES,
        MAX_SEARCH_CACHE_BYTES,
        MAX_SEARCH_CACHE_ENTRY_BYTES,
    ));
}

fn now_unix_seconds() -> i64 {
    (Date::now().as_millis() / 1000) as i64
}

fn apply_base_security_headers(headers: &mut Headers) {
    let _ = headers.set("X-Content-Type-Options", "nosniff");
    let _ = headers.set("Referrer-Policy", "no-referrer");
}

pub(crate) fn with_security_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    apply_base_security_headers(headers);
    let _ = headers.set("Cache-Control", "no-store");
    resp
}

fn with_html_security_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    apply_base_security_headers(headers);
    let _ = headers.set("Content-Security-Policy", HTML_CSP);
    let _ = headers.set(
        "Strict-Transport-Security",
        "max-age=31536000; includeSubDomains",
    );
    let _ = headers.set("X-Frame-Options", "DENY");
    let _ = headers.set(
        "Permissions-Policy",
        "camera=(), microphone=(), geolocation=()",
    );
    let _ = headers.set("Cache-Control", "no-cache");
    resp
}

fn with_og_image_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    apply_base_security_headers(headers);
    let _ = headers.set("Content-Type", "image/png");
    let _ = headers.set("Cache-Control", "public, max-age=3600");
    let _ = headers.set("Cross-Origin-Resource-Policy", "same-origin");
    resp
}

fn json_ok<T: serde::Serialize>(data: &T) -> Result<Response> {
    Ok(with_security_headers(Response::from_json(data)?))
}

fn private_cached_json_ok(cached: CachedJson) -> Result<Response> {
    let mut resp = Response::ok(cached.body)?;
    let headers = resp.headers_mut();
    let _ = headers.set("Content-Type", "application/json");
    let _ = headers.set("X-Cache", cached.status.as_header_value());
    Ok(with_security_headers(resp))
}

fn public_cached_json_ok(cached: CachedJson) -> Result<Response> {
    let mut resp = Response::ok(cached.body)?;
    let headers = resp.headers_mut();
    apply_base_security_headers(headers);
    let _ = headers.set("Content-Type", "application/json");
    let _ = headers.set("Cache-Control", "public, max-age=3600");
    let _ = headers.set("X-Cache", cached.status.as_header_value());
    Ok(resp)
}

fn is_json_content_type(header_val: Option<&str>) -> bool {
    let Some(raw) = header_val else {
        return false;
    };
    let media_type = raw.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/json")
}

pub(crate) fn content_length_exceeds(headers: &Headers, max_bytes: usize) -> bool {
    headers
        .get("content-length")
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .is_some_and(|len| len > max_bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BoundedReadError<E> {
    TooLarge,
    Io(E),
}

pub(crate) async fn read_bounded_stream<S, E>(
    mut stream: S,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, BoundedReadError<E>>
where
    S: Stream<Item = std::result::Result<Vec<u8>, E>> + Unpin,
{
    let mut bytes = Vec::with_capacity(max_bytes.min(4096));
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(BoundedReadError::Io)?;
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(BoundedReadError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn read_bounded_json<T: serde::de::DeserializeOwned>(
    req: &mut Request,
) -> std::result::Result<T, ApiError> {
    let content_type = req.headers().get("content-type").ok().flatten();
    if !is_json_content_type(content_type.as_deref()) {
        return Err(ApiError::UnsupportedMediaType);
    }

    if content_length_exceeds(req.headers(), MAX_BODY_BYTES) {
        return Err(ApiError::PayloadTooLarge);
    }

    let stream = req.stream().map_err(|e| ApiError::BadRequest {
        client_message: "Failed to read request body.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;

    let bytes = match read_bounded_stream(stream, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(BoundedReadError::TooLarge) => return Err(ApiError::PayloadTooLarge),
        Err(BoundedReadError::Io(e)) => {
            return Err(ApiError::BadRequest {
                client_message: "Failed to read request body.".to_string(),
                internal_detail: Some(e.to_string()),
            });
        }
    };

    serde_json::from_slice(&bytes).map_err(|e| ApiError::BadRequest {
        client_message: "Invalid JSON request body.".to_string(),
        internal_detail: Some(format!("JSON parse error: {e}")),
    })
}

#[derive(serde::Serialize)]
struct BacktestCacheKey<'a> {
    portfolio: &'a Portfolio,
    initial_capital: f64,
    risk_free_rate: RiskFreeRate,
    align_to_benchmarks: bool,
    include_benchmarks: bool,
    start_date: Option<&'a str>,
    end_date: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    price_feeds: &'a BTreeMap<String, PriceFeedRule>,
}

fn backtest_cache_key(
    body: &BacktestRequest,
    validated_portfolio: &Portfolio,
) -> std::result::Result<String, ApiError> {
    let key = BacktestCacheKey {
        portfolio: validated_portfolio,
        initial_capital: body.initial_capital,
        risk_free_rate: body.risk_free_rate,
        align_to_benchmarks: body.align_to_benchmarks,
        include_benchmarks: body.include_benchmarks,
        start_date: body.start_date.as_deref(),
        end_date: body.end_date.as_deref(),
        price_feeds: &body.price_feeds,
    };
    serde_json::to_string(&key).map_err(|e| ApiError::Internal {
        detail: format!("Failed to serialize backtest cache key: {e}"),
    })
}

async fn execute_backtest_with_cache<C, A, S>(
    body: &BacktestRequest,
    cache: &C,
    api: &A,
    store: &S,
    now_unix_secs: i64,
) -> std::result::Result<CachedJson, ApiError>
where
    C: JsonResponseCache,
    A: PriceApi,
    S: DataStore,
{
    let spec = backtest::validate_portfolio_request(body)?;
    let catalog = AssetCatalog::default().with_overrides(&body.price_feeds)?;
    let cache_key = backtest_cache_key(body, &spec)?;

    load_or_compute_json(
        cache,
        &cache_key,
        BACKTEST_MEMORY_CACHE_TTL_SECS,
        || async {
            let logical_tickers = body.required_tickers(&spec);
            let market_data = MarketData::load_with_catalog(
                &logical_tickers,
                api,
                store,
                now_unix_secs,
                FreshnessPolicy::AppendIfStale,
                &catalog,
            )
            .await?;
            let rf_schedule = RiskFreeSchedule::from_rate(
                body.risk_free_rate,
                market_data.bars(RISK_FREE_RATE_TICKER),
            );
            let resp = backtest::run_portfolio_backtest_with_catalog(
                body,
                spec,
                rf_schedule,
                &market_data,
                &catalog,
            )?;
            serde_json::to_string(&resp).map_err(|e| ApiError::Internal {
                detail: format!("Failed to serialize backtest response: {e}"),
            })
        },
    )
    .await
}

fn kv_store(env: &Env) -> std::result::Result<CloudflareKvDataStore, ApiError> {
    let kv = env.kv(KV_BINDING).map_err(|e| ApiError::Internal {
        detail: format!("Missing {KV_BINDING} KV binding: {e}"),
    })?;
    Ok(CloudflareKvDataStore::new(kv))
}

fn parse_og_query(
    req: &Request,
) -> std::result::Result<(share::ChartQuery, Vec<String>), ApiError> {
    let url = req.url().map_err(|e| ApiError::BadRequest {
        client_message: "Invalid request URL.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;
    let raw_query = url.query().unwrap_or("");
    let query = share::ChartQuery::parse_strict(raw_query)?;
    let tickers = query.required_tickers(og_chart::MAX_OG_TICKERS)?;
    Ok((query, tickers))
}

fn parse_search_query(req: &Request) -> std::result::Result<(String, String), ApiError> {
    let url = req.url().map_err(|e| ApiError::BadRequest {
        client_message: "Invalid request URL.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;
    let raw_query = url
        .query_pairs()
        .find_map(|(k, v)| (k == "q").then(|| v.into_owned()))
        .unwrap_or_default();
    let Some(normalized) = normalize_search_query(&raw_query) else {
        return Err(ApiError::BadRequest {
            client_message: "Query parameter 'q' must be 1 to 64 characters.".to_string(),
            internal_detail: None,
        });
    };
    let origin = url.origin().ascii_serialization();
    let canonical_cache_url = format!(
        "{origin}/api/search?q={}",
        encode_query_component(&normalized.to_ascii_lowercase())
    );
    Ok((normalized, canonical_cache_url))
}

async fn handle_search(
    normalized_query: &str,
) -> std::result::Result<SearchResponsePayload, ApiError> {
    let now = now_unix_seconds();
    let mem_cache = SEARCH_MEMORY_CACHE.with(Rc::clone);
    let provider = SearchProvider::new(WorkerHttpClient);
    execute_search_with_cache(normalized_query, &mem_cache.at(now), &provider).await
}

async fn handle_backtest(mut req: Request, env: &Env) -> std::result::Result<CachedJson, ApiError> {
    let body: BacktestRequest = read_bounded_json(&mut req).await?;
    let now = now_unix_seconds();
    let series_cache = SERIES_MEMORY_CACHE.with(Rc::clone);
    let store = MemoryCachedDataStore::new(kv_store(env)?, &series_cache, now);
    let mem_cache = BACKTEST_MEMORY_CACHE.with(Rc::clone);
    let price_api = CompositePriceApi::from_http(WorkerHttpClient);
    execute_backtest_with_cache(&body, &mem_cache.at(now), &price_api, &store, now).await
}

fn parse_og_request(
    req: &Request,
) -> std::result::Result<(share::ChartQuery, Vec<String>, String), ApiError> {
    let url = req.url().map_err(|e| ApiError::BadRequest {
        client_message: "Invalid request URL.".to_string(),
        internal_detail: Some(e.to_string()),
    })?;
    let (query, tickers) = parse_og_query(req)?;
    let origin = url.origin().ascii_serialization();
    let canonical_cache_url = format!(
        "{origin}/api/og-chart.png?{}",
        query.canonical_cache_query()
    );
    Ok((query, tickers, canonical_cache_url))
}

async fn handle_og_chart(
    query: &share::ChartQuery,
    tickers: &[String],
    env: &Env,
) -> std::result::Result<Vec<u8>, ApiError> {
    let now = now_unix_seconds();
    let series_cache = SERIES_MEMORY_CACHE.with(Rc::clone);
    let store = MemoryCachedDataStore::new(kv_store(env)?, &series_cache, now);
    let market_data = MarketData::load_cached(tickers, &store).await?;

    Ok(og_chart::build_og_chart(query, &market_data)?)
}

fn is_public_cache_control(cache_control: Option<&str>) -> bool {
    let Some(header) = cache_control else {
        return false;
    };
    let lower = header.to_ascii_lowercase();
    lower.contains("public") && !lower.contains("no-store") && !lower.contains("private")
}

/// Serves a public cacheable GET response through Cloudflare's free PoP-shared Cache API
/// (`Cache::default()`) keyed on a validated, canonical URL. Never caches non-200 or
/// `no-store`/`private` responses (such as degraded search responses), and fails open cleanly
/// if the edge cache is unavailable.
async fn serve_with_edge_cache<F, Fut>(canonical_cache_url: &str, compute: F) -> Result<Response>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Response>>,
{
    let edge_cache = Cache::default();

    if let Ok(Some(mut hit)) = edge_cache.get(canonical_cache_url, false).await {
        let _ = hit.headers_mut().set("X-Cache", "EDGE-HIT");
        return Ok(hit);
    }

    let mut resp = compute().await?;
    let cache_control = resp.headers().get("cache-control").ok().flatten();
    if resp.status_code() == 200
        && is_public_cache_control(cache_control.as_deref())
        && let Ok(cloned) = resp.cloned()
    {
        let _ = edge_cache.put(canonical_cache_url, cloned).await;
    }
    Ok(resp)
}

async fn handle_spa_html(req: Request, env: &Env) -> Result<Response> {
    let url = req.url()?;
    let origin = url.origin().ascii_serialization();
    let path = url.path();
    let raw_query = url.query().unwrap_or("");

    let assets = env.assets(ASSETS_BINDING)?;
    // Use a fixed internal asset origin so user-supplied Host headers never influence asset lookup.
    let mut index_resp = assets
        .fetch("https://assets.local/index.html", None)
        .await?;
    if index_resp.status_code() != 200 {
        console_error!(
            "{}",
            serde_json::json!({
                "event": "assets_index_fetch_failed",
                "status": index_resp.status_code()
            })
        );
        return Ok(with_security_headers(Response::error(
            "Service temporarily unavailable.",
            503,
        )?));
    }
    let html = index_resp.text().await?;
    let og = share::build_og_metadata(&origin, path, raw_query);
    let rendered = share::inject_og_meta_tags(&html, &og);
    Ok(with_html_security_headers(Response::from_html(rendered)?))
}

fn handle_spa_head() -> Result<Response> {
    let mut resp = Response::empty()?;
    let _ = resp
        .headers_mut()
        .set("Content-Type", "text/html; charset=utf-8");
    Ok(with_html_security_headers(resp))
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let mut router = Router::new()
        .get("/api/health", |_req, _ctx| {
            json_ok(&serde_json::json!({ "status": "ok", "runtime": "cloudflare-workers" }))
        })
        .get_async("/api/search", |req, _ctx| async move {
            let (normalized_query, cache_url) = match parse_search_query(&req) {
                Ok(parsed) => parsed,
                Err(err) => return err.into_response(),
            };
            serve_with_edge_cache(&cache_url, || async move {
                match handle_search(&normalized_query).await {
                    Ok(resp) if resp.cacheable => public_cached_json_ok(resp.cached),
                    Ok(resp) => private_cached_json_ok(resp.cached),
                    Err(err) => err.into_response(),
                }
            })
            .await
        })
        .post_async("/api/backtest", |req, ctx| async move {
            match handle_backtest(req, &ctx.env).await {
                Ok(cached) => private_cached_json_ok(cached),
                Err(err) => err.into_response(),
            }
        })
        .get_async("/api/og-chart.png", |req, ctx| async move {
            let (query, tickers, cache_url) = match parse_og_request(&req) {
                Ok(parsed) => parsed,
                Err(err) => return err.into_response(),
            };
            serve_with_edge_cache(&cache_url, || async move {
                match handle_og_chart(&query, &tickers, &ctx.env).await {
                    Ok(png_bytes) => Ok(with_og_image_headers(Response::from_bytes(png_bytes)?)),
                    Err(err) => err.into_response(),
                }
            })
            .await
        })
        .head_async("/api/og-chart.png", |req, _ctx| async move {
            match parse_og_query(&req) {
                Ok(_) => Ok(with_og_image_headers(Response::empty()?)),
                Err(err) => err.into_response(),
            }
        });

    for &path in SPA_ROUTES {
        router = router
            .get_async(path, |req, ctx| async move {
                handle_spa_html(req, &ctx.env).await
            })
            .head(path, |_req, _ctx| handle_spa_head());
    }

    router.run(req, env).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cache::CacheStatus;
    use backtester_core::error::MarketDataError;
    use backtester_core::models::{DailyBar, PriceSeries, TickerMetadata};
    use backtester_core::portfolio::{AllocationTarget, PortfolioSlice};
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    pub(crate) fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = pin!(future);
        loop {
            if let Poll::Ready(output) = fut.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    struct CountingPriceApi {
        series_by_symbol: HashMap<String, PriceSeries>,
        fetch_calls: Cell<usize>,
    }

    impl CountingPriceApi {
        fn with_vt_history() -> Self {
            let bars = vec![
                DailyBar {
                    date: "2026-01-02".to_string(),
                    close: 100.0,
                    adj_close: 100.0,
                },
                DailyBar {
                    date: "2026-01-05".to_string(),
                    close: 105.0,
                    adj_close: 105.0,
                },
                DailyBar {
                    date: "2026-01-06".to_string(),
                    close: 110.0,
                    adj_close: 110.0,
                },
            ];
            let mut series_by_symbol = HashMap::new();
            series_by_symbol.insert(
                "VT".to_string(),
                PriceSeries::new("VT", None, None, bars, 0),
            );
            Self {
                series_by_symbol,
                fetch_calls: Cell::new(0),
            }
        }
    }

    impl PriceApi for CountingPriceApi {
        async fn fetch_full_history(
            &self,
            symbol: &str,
            _now_unix_secs: i64,
        ) -> std::result::Result<PriceSeries, MarketDataError> {
            self.fetch_calls.set(self.fetch_calls.get() + 1);
            self.series_by_symbol
                .get(symbol)
                .cloned()
                .ok_or_else(|| MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                })
        }
    }

    struct CountingDataStore {
        entries: RefCell<HashMap<String, PriceSeries>>,
        missing: RefCell<HashSet<String>>,
        reads: Cell<usize>,
        writes: Cell<usize>,
    }

    impl CountingDataStore {
        fn empty() -> Self {
            Self {
                entries: RefCell::new(HashMap::new()),
                missing: RefCell::new(HashSet::new()),
                reads: Cell::new(0),
                writes: Cell::new(0),
            }
        }
    }

    impl DataStore for CountingDataStore {
        async fn ticker(
            &self,
            symbol: &str,
        ) -> std::result::Result<Option<PriceSeries>, MarketDataError> {
            self.reads.set(self.reads.get() + 1);
            Ok(self.entries.borrow().get(symbol).cloned())
        }

        async fn save_ticker(
            &self,
            series: &PriceSeries,
            synced_at: i64,
        ) -> std::result::Result<TickerMetadata, MarketDataError> {
            self.writes.set(self.writes.get() + 1);
            let mut stored = series.clone();
            stored.metadata.last_synced_at = synced_at;
            let meta = stored.metadata.clone();
            self.entries
                .borrow_mut()
                .insert(stored.metadata.symbol.clone(), stored);
            Ok(meta)
        }

        async fn is_missing(&self, symbol: &str) -> std::result::Result<bool, MarketDataError> {
            Ok(self.missing.borrow().contains(symbol))
        }

        async fn mark_missing(
            &self,
            symbol: &str,
            _synced_at: i64,
        ) -> std::result::Result<(), MarketDataError> {
            self.missing.borrow_mut().insert(symbol.to_string());
            Ok(())
        }
    }

    fn sample_vt_request(initial_capital: f64) -> BacktestRequest {
        BacktestRequest {
            portfolio: Portfolio {
                name: "VT Only".to_string(),
                slices: vec![PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "VT".to_string(),
                    },
                    weight: 100.0,
                }],
                strategies: Vec::new(),
            },
            initial_capital,
            risk_free_rate: RiskFreeRate::Fixed { rate_pct: 4.0 },
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
            price_feeds: BTreeMap::new(),
        }
    }

    #[test]
    fn backtest_request_hits_backend_then_serves_repeat_request_from_memory_cache() {
        let cache = BoundedMemoryCache::new(
            MAX_BACKTEST_CACHE_ENTRIES,
            MAX_BACKTEST_CACHE_BYTES,
            MAX_BACKTEST_CACHE_ENTRY_BYTES,
        );
        let api = CountingPriceApi::with_vt_history();
        let store = CountingDataStore::empty();
        let req = sample_vt_request(10_000.0);
        let t0 = 1_700_000_000;

        // First request: misses in-memory cache and hits the backend (store + upstream API).
        let first = block_on(execute_backtest_with_cache(
            &req,
            &cache.at(t0),
            &api,
            &store,
            t0,
        ))
        .expect("first backtest request should succeed");

        assert_eq!(first.status, CacheStatus::Miss);
        assert_eq!(cache.lookups(), 1);
        assert_eq!(cache.hits(), 0);
        assert_eq!(api.fetch_calls.get(), 1, "first request must hit PriceApi");
        assert_eq!(store.reads.get(), 1, "first request must read DataStore");
        assert_eq!(store.writes.get(), 1, "first request must persist bars");
        assert!(first.body.contains("\"VT Only\""));

        // Second identical request: served directly from the in-memory cache; backend untouched.
        let second = block_on(execute_backtest_with_cache(
            &req,
            &cache.at(t0 + 60),
            &api,
            &store,
            t0 + 60,
        ))
        .expect("repeat backtest request should succeed from cache");

        assert_eq!(second.status, CacheStatus::Hit);
        assert_eq!(
            cache.lookups(),
            2,
            "cache must be queried on repeat request"
        );
        assert_eq!(
            cache.hits(),
            1,
            "repeat request must hit the in-memory cache"
        );
        assert_eq!(
            api.fetch_calls.get(),
            1,
            "repeat request must not call PriceApi again"
        );
        assert_eq!(
            store.reads.get(),
            1,
            "repeat request must not read DataStore again"
        );
        assert_eq!(
            store.writes.get(),
            1,
            "repeat request must not write DataStore again"
        );
        assert_eq!(second.body, first.body);
    }

    #[test]
    fn different_backtest_requests_produce_distinct_cache_keys() {
        let req_10k = sample_vt_request(10_000.0);
        let spec_10k = backtest::validate_portfolio_request(&req_10k).expect("valid 10k req");
        let key_10k = backtest_cache_key(&req_10k, &spec_10k).expect("key 10k");

        let req_25k = sample_vt_request(25_000.0);
        let spec_25k = backtest::validate_portfolio_request(&req_25k).expect("valid 25k req");
        let key_25k = backtest_cache_key(&req_25k, &spec_25k).expect("key 25k");

        assert_ne!(key_10k, key_25k);
        assert!(!key_10k.is_empty());

        let mut req_with_feed = sample_vt_request(10_000.0);
        req_with_feed
            .price_feeds
            .insert("VT".to_string(), PriceFeedRule::Direct);
        let key_with_feed = backtest_cache_key(&req_with_feed, &spec_10k).expect("key with feed");
        assert_ne!(key_10k, key_with_feed);
    }

    #[test]
    fn read_bounded_stream_aborts_before_buffering_past_limit() {
        let within_limit = futures_util::stream::iter([
            Ok::<Vec<u8>, &'static str>(b"hello ".to_vec()),
            Ok(b"world".to_vec()),
        ]);
        let bytes = block_on(read_bounded_stream(within_limit, 11)).expect("within limit");
        assert_eq!(bytes, b"hello world");

        let oversized = futures_util::stream::iter([
            Ok::<Vec<u8>, &'static str>(vec![b'a'; 8]),
            Ok(vec![b'b'; 8]),
        ]);
        let err = block_on(read_bounded_stream(oversized, 10)).expect_err("must reject > 10 bytes");
        assert_eq!(err, BoundedReadError::TooLarge);
    }

    #[test]
    fn public_cache_control_guard_rejects_no_store_and_private_responses() {
        assert!(is_public_cache_control(Some("public, max-age=3600")));
        assert!(!is_public_cache_control(Some("no-store")));
        assert!(!is_public_cache_control(Some("private, max-age=60")));
        assert!(!is_public_cache_control(Some("public, no-store")));
        assert!(!is_public_cache_control(None));
    }
}
