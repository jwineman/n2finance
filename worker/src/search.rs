//! Cloudflare Workers adapter for `GET /api/search?q=<query>`, fanning out in parallel to
//! Yahoo Finance `/v1/finance/search` and GeckoTerminal `/api/v2/search/pools` with in-isolate
//! caching (no KV writes on search keystrokes).

use crate::cache::{CacheStatus, CachedJson, JsonResponseCache};
use crate::error::ApiError;
use backtester_core::search::{
    TickerSearchResponse, encode_query_component, merge_search_results, normalize_search_query,
    parse_geckoterminal_search_pools_json, parse_yahoo_search_json,
};
use backtester_core::yahoo_parse::{YAHOO_HOSTS, YAHOO_USER_AGENT};
use futures_util::future::join;
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

pub(crate) const SEARCH_CACHE_TTL_SECS: u64 = 60 * 60; // 1 hour
pub(crate) const MAX_SEARCH_CACHE_ENTRIES: usize = 128;
pub(crate) const MAX_SEARCH_CACHE_BYTES: usize = 1024 * 1024; // 1 MiB
pub(crate) const MAX_SEARCH_CACHE_ENTRY_BYTES: usize = 32 * 1024; // 32 KiB
const MAX_SEARCH_BODY_BYTES: usize = 512 * 1024; // 512 KiB
const GECKOTERMINAL_SEARCH_BASE: &str = "https://api.geckoterminal.com/api/v2/search/pools";

struct SearchRequestSpec {
    url: String,
    headers: Vec<(&'static str, &'static str)>,
    redirect: RequestRedirect,
}

impl SearchRequestSpec {
    fn into_worker_request(self) -> Option<Request> {
        let headers = Headers::new();
        for (name, value) in self.headers {
            let _ = headers.set(name, value);
        }
        let mut init = RequestInit::new();
        init.with_method(Method::Get)
            .with_headers(headers)
            .with_redirect(self.redirect);
        Request::new_with_init(&self.url, &init).ok()
    }
}

fn build_yahoo_search_spec(query: &str) -> SearchRequestSpec {
    let encoded = encode_query_component(query);
    SearchRequestSpec {
        url: format!(
            "https://{}/v1/finance/search?q={encoded}&quotesCount=12&newsCount=0&listsCount=0",
            YAHOO_HOSTS[0]
        ),
        headers: vec![
            ("User-Agent", YAHOO_USER_AGENT),
            ("Accept", "application/json"),
        ],
        redirect: RequestRedirect::Manual,
    }
}

fn build_geckoterminal_search_spec(query: &str) -> SearchRequestSpec {
    let encoded = encode_query_component(query);
    SearchRequestSpec {
        url: format!("{GECKOTERMINAL_SEARCH_BASE}?query={encoded}&page=1"),
        headers: vec![("Accept", "application/json")],
        redirect: RequestRedirect::Manual,
    }
}

async fn fetch_search_body_bounded(spec: SearchRequestSpec) -> Option<String> {
    let req = spec.into_worker_request()?;
    let mut resp = Fetch::Request(req).send().await.ok()?;
    let status = resp.status_code();
    if !(200..300).contains(&status) {
        return None;
    }
    if crate::content_length_exceeds(resp.headers(), MAX_SEARCH_BODY_BYTES) {
        return None;
    }
    let stream = resp.stream().ok()?;
    let bytes = crate::read_bounded_stream(stream, MAX_SEARCH_BODY_BYTES)
        .await
        .ok()?;
    String::from_utf8(bytes).ok()
}

pub(crate) trait SearchHttp {
    fn fetch_yahoo(&self, query: &str) -> impl Future<Output = Option<String>>;
    fn fetch_geckoterminal(&self, query: &str) -> impl Future<Output = Option<String>>;
}

pub(crate) struct WorkerSearchHttp;

impl SearchHttp for WorkerSearchHttp {
    async fn fetch_yahoo(&self, query: &str) -> Option<String> {
        fetch_search_body_bounded(build_yahoo_search_spec(query)).await
    }

    async fn fetch_geckoterminal(&self, query: &str) -> Option<String> {
        fetch_search_body_bounded(build_geckoterminal_search_spec(query)).await
    }
}

/// Executes a normalized ticker search through `cache`, fanning out to Yahoo Finance and
/// GeckoTerminal on a cache miss and gracefully degrading if either provider fails.
///
/// # Errors
/// Returns [`ApiError::BadRequest`] if the query is empty or exceeds the maximum length.
pub(crate) async fn execute_search_with_cache<C, H>(
    raw_query: &str,
    cache: &C,
    http: &H,
) -> std::result::Result<CachedJson, ApiError>
where
    C: JsonResponseCache,
    H: SearchHttp,
{
    let Some(query) = normalize_search_query(raw_query) else {
        return Err(ApiError::BadRequest {
            client_message: "Query parameter 'q' must be 1 to 64 characters.".to_string(),
            internal_detail: None,
        });
    };

    let cache_key = format!("search:v3:{}", query.to_ascii_lowercase());
    if let Ok(Some(body)) = cache.get_json(&cache_key).await
        && !body.is_empty()
    {
        return Ok(CachedJson {
            body,
            status: CacheStatus::Hit,
        });
    }

    let should_query_dex = query.len() >= 2;
    let (yahoo_body, gecko_body) = if should_query_dex {
        join(http.fetch_yahoo(&query), http.fetch_geckoterminal(&query)).await
    } else {
        (http.fetch_yahoo(&query).await, None)
    };

    let yahoo_results = yahoo_body
        .as_deref()
        .map(parse_yahoo_search_json)
        .unwrap_or_default();
    let onchain_results = gecko_body
        .as_deref()
        .map(parse_geckoterminal_search_pools_json)
        .unwrap_or_default();

    let response = TickerSearchResponse {
        results: merge_search_results(&query, yahoo_results, onchain_results),
        query,
    };
    let body = serde_json::to_string(&response).map_err(|e| ApiError::Internal {
        detail: format!("Failed to serialize search response: {e}"),
    })?;

    // Only cache when every queried provider responded, so a transient 429/timeout from
    // GeckoTerminal or Yahoo never poisons the cache with partial or empty results for 1 hour.
    let all_queried_succeeded = yahoo_body.is_some() && (!should_query_dex || gecko_body.is_some());
    if all_queried_succeeded {
        let _ = cache
            .put_json(&cache_key, &body, SEARCH_CACHE_TTL_SECS)
            .await;
    }

    Ok(CachedJson {
        body,
        status: CacheStatus::Miss,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{BoundedMemoryCache, CacheStatus};
    use crate::tests::block_on;
    use std::cell::Cell;

    struct StubSearchHttp {
        yahoo_body: Option<&'static str>,
        gecko_body: Option<&'static str>,
        yahoo_calls: Cell<usize>,
        gecko_calls: Cell<usize>,
    }

    impl SearchHttp for StubSearchHttp {
        async fn fetch_yahoo(&self, _query: &str) -> Option<String> {
            self.yahoo_calls.set(self.yahoo_calls.get() + 1);
            self.yahoo_body.map(str::to_string)
        }

        async fn fetch_geckoterminal(&self, _query: &str) -> Option<String> {
            self.gecko_calls.set(self.gecko_calls.get() + 1);
            self.gecko_body.map(str::to_string)
        }
    }

    #[test]
    fn search_request_specs_use_manual_redirects_and_percent_encode_queries() {
        let yahoo = build_yahoo_search_spec("HYPE&foo=bar");
        assert_eq!(<&str>::from(yahoo.redirect), "manual");
        assert!(yahoo.url.contains("q=HYPE%26foo%3Dbar&quotesCount=12"));

        let gecko = build_geckoterminal_search_spec("DRV #1");
        assert_eq!(<&str>::from(gecko.redirect), "manual");
        assert_eq!(
            gecko.url,
            "https://api.geckoterminal.com/api/v2/search/pools?query=DRV%20%231&page=1"
        );
    }

    #[test]
    fn search_fans_out_on_miss_caches_in_memory_and_serves_repeat_without_upstream_calls() {
        let yahoo_json = r#"{
          "quotes": [
            { "symbol": "DRV", "shortname": "Direxion Daily Real Estate Bear 3X", "quoteType": "ETF", "exchDisp": "NYSEArca" }
          ]
        }"#;
        let gecko_json = r#"{
          "data": [
            {
              "attributes": { "name": "DRV / USDC", "reserve_in_usd": "1298712.17", "volume_usd": { "h24": "469038.57" } },
              "relationships": { "base_token": { "data": { "id": "base_0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083" } } }
            }
          ]
        }"#;

        let http = StubSearchHttp {
            yahoo_body: Some(yahoo_json),
            gecko_body: Some(gecko_json),
            yahoo_calls: Cell::new(0),
            gecko_calls: Cell::new(0),
        };
        let cache = BoundedMemoryCache::new(
            MAX_SEARCH_CACHE_ENTRIES,
            MAX_SEARCH_CACHE_BYTES,
            MAX_SEARCH_CACHE_ENTRY_BYTES,
        );

        let first = block_on(execute_search_with_cache("drv", &cache.at(1_000), &http))
            .expect("first search should succeed");
        assert_eq!(first.status, CacheStatus::Miss);
        assert_eq!(http.yahoo_calls.get(), 1);
        assert_eq!(http.gecko_calls.get(), 1);
        let parsed: TickerSearchResponse =
            serde_json::from_str(&first.body).expect("valid JSON response");
        assert_eq!(parsed.results.len(), 2);
        assert_eq!(parsed.results[0].symbol, "DRV");
        assert_eq!(
            parsed.results[1].symbol,
            "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"
        );

        // Case-insensitive repeat hits memory cache with ZERO upstream calls
        let second = block_on(execute_search_with_cache("DRV", &cache.at(1_060), &http))
            .expect("repeat search should hit cache");
        assert_eq!(second.status, CacheStatus::Hit);
        assert_eq!(http.yahoo_calls.get(), 1);
        assert_eq!(http.gecko_calls.get(), 1);
    }

    #[test]
    fn search_degrades_gracefully_when_one_provider_fails_and_skips_dex_for_single_char() {
        let yahoo_only = StubSearchHttp {
            yahoo_body: Some(
                r#"{ "quotes": [{ "symbol": "V", "shortname": "Visa Inc.", "quoteType": "EQUITY", "exchDisp": "NYSE" }] }"#,
            ),
            gecko_body: None,
            yahoo_calls: Cell::new(0),
            gecko_calls: Cell::new(0),
        };
        let cache = BoundedMemoryCache::new(16, 65_536, 16_384);

        let single = block_on(execute_search_with_cache(
            "V",
            &cache.at(1_000),
            &yahoo_only,
        ))
        .expect("1-char search should succeed");
        assert_eq!(yahoo_only.yahoo_calls.get(), 1);
        assert_eq!(
            yahoo_only.gecko_calls.get(),
            0,
            "single-char query must skip GeckoTerminal DEX search"
        );
        let parsed: TickerSearchResponse = serde_json::from_str(&single.body).unwrap();
        assert_eq!(parsed.results.len(), 1);
        assert_eq!(parsed.results[0].symbol, "V");

        // Multi-char query where GeckoTerminal fails (returns None) still returns Yahoo results,
        // and intentionally does NOT poison the cache with degraded partial data.
        let degraded = block_on(execute_search_with_cache(
            "Visa",
            &cache.at(1_000),
            &yahoo_only,
        ))
        .expect("should degrade gracefully when GeckoTerminal fails");
        assert_eq!(degraded.status, CacheStatus::Miss);
        assert_eq!(yahoo_only.gecko_calls.get(), 1);
        let parsed2: TickerSearchResponse = serde_json::from_str(&degraded.body).unwrap();
        assert_eq!(parsed2.results.len(), 1);

        let retry = block_on(execute_search_with_cache(
            "Visa",
            &cache.at(1_060),
            &yahoo_only,
        ))
        .expect("degraded response should not have been cached");
        assert_eq!(retry.status, CacheStatus::Miss);
        assert_eq!(yahoo_only.gecko_calls.get(), 2);
    }
}
