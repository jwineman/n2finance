//! Cloudflare Workers caching adapter for `GET /api/search?q=<query>`.
//!
//! Delegates provider fan-out and ranking to [`backtester_web::providers::SearchProvider`] and
//! wraps it with a bounded in-isolate JSON cache (zero KV writes on search keystrokes).

use crate::cache::{CacheStatus, CachedJson, JsonResponseCache};
use crate::error::ApiError;
use backtester_web::http::HttpClient;
use backtester_web::providers::SearchProvider;
use backtester_web::search::normalize_search_query;

pub(crate) const SEARCH_CACHE_TTL_SECS: u64 = 60 * 60; // 1 hour
pub(crate) const MAX_SEARCH_CACHE_ENTRIES: usize = 128;
pub(crate) const MAX_SEARCH_CACHE_BYTES: usize = 1024 * 1024; // 1 MiB
pub(crate) const MAX_SEARCH_CACHE_ENTRY_BYTES: usize = 32 * 1024; // 32 KiB

/// JSON response and cacheability outcome for `GET /api/search`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchResponsePayload {
    pub(crate) cached: CachedJson,
    /// `true` only when served from cache or every queried provider succeeded; `false` when
    /// degraded by a transient upstream failure so edge/HTTP caches serve `Cache-Control: no-store`.
    pub(crate) cacheable: bool,
}

/// Executes a normalized ticker search through `cache`, fanning out to Yahoo Finance and
/// GeckoTerminal on a cache miss and gracefully degrading if either provider fails.
///
/// # Errors
/// Returns [`ApiError::BadRequest`] if the query is empty or exceeds the maximum length.
pub(crate) async fn execute_search_with_cache<C, H>(
    raw_query: &str,
    cache: &C,
    provider: &SearchProvider<H>,
) -> std::result::Result<SearchResponsePayload, ApiError>
where
    C: JsonResponseCache,
    H: HttpClient,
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
        return Ok(SearchResponsePayload {
            cached: CachedJson {
                body,
                status: CacheStatus::Hit,
            },
            cacheable: true,
        });
    }

    let outcome = provider.search(&query).await;
    let body = serde_json::to_string(&outcome.response).map_err(|e| ApiError::Internal {
        detail: format!("Failed to serialize search response: {e}"),
    })?;

    // Only cache when every queried provider responded, so a transient 429/timeout from
    // GeckoTerminal or Yahoo never poisons the in-isolate or edge cache for 1 hour.
    if outcome.all_queried_succeeded {
        let _ = cache
            .put_json(&cache_key, &body, SEARCH_CACHE_TTL_SECS)
            .await;
    }

    Ok(SearchResponsePayload {
        cached: CachedJson {
            body,
            status: CacheStatus::Miss,
        },
        cacheable: outcome.all_queried_succeeded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{BoundedMemoryCache, CacheStatus};
    use crate::tests::block_on;
    use backtester_web::http::{HttpRequest, HttpResponse};
    use backtester_web::search::TickerSearchResponse;
    use std::cell::Cell;

    struct StubSearchHttp {
        yahoo_body: Option<&'static str>,
        gecko_body: Option<&'static str>,
        yahoo_calls: Cell<usize>,
        gecko_calls: Cell<usize>,
    }

    impl HttpClient for &StubSearchHttp {
        async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
            if req.url.contains("finance.yahoo.com") {
                self.yahoo_calls.set(self.yahoo_calls.get() + 1);
                match self.yahoo_body {
                    Some(body) => Ok(HttpResponse {
                        status: 200,
                        body: body.to_string(),
                    }),
                    None => Ok(HttpResponse {
                        status: 503,
                        body: String::new(),
                    }),
                }
            } else {
                self.gecko_calls.set(self.gecko_calls.get() + 1);
                match self.gecko_body {
                    Some(body) => Ok(HttpResponse {
                        status: 200,
                        body: body.to_string(),
                    }),
                    None => Ok(HttpResponse {
                        status: 429,
                        body: String::new(),
                    }),
                }
            }
        }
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
        let provider = SearchProvider::new(&http);
        let cache = BoundedMemoryCache::new(
            MAX_SEARCH_CACHE_ENTRIES,
            MAX_SEARCH_CACHE_BYTES,
            MAX_SEARCH_CACHE_ENTRY_BYTES,
        );

        let first = block_on(execute_search_with_cache(
            "drv",
            &cache.at(1_000),
            &provider,
        ))
        .expect("first search should succeed");
        assert_eq!(first.cached.status, CacheStatus::Miss);
        assert!(first.cacheable);
        assert_eq!(http.yahoo_calls.get(), 1);
        assert_eq!(http.gecko_calls.get(), 1);
        let parsed: TickerSearchResponse =
            serde_json::from_str(&first.cached.body).expect("valid JSON response");
        assert_eq!(parsed.results.len(), 2);
        assert_eq!(parsed.results[0].symbol, "DRV");
        assert_eq!(
            parsed.results[1].symbol,
            "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"
        );

        // Case-insensitive repeat hits memory cache with ZERO upstream calls
        let second = block_on(execute_search_with_cache(
            "DRV",
            &cache.at(1_060),
            &provider,
        ))
        .expect("repeat search should hit cache");
        assert_eq!(second.cached.status, CacheStatus::Hit);
        assert!(second.cacheable);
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
        let provider = SearchProvider::new(&yahoo_only);
        let cache = BoundedMemoryCache::new(16, 65_536, 16_384);

        let single = block_on(execute_search_with_cache("V", &cache.at(1_000), &provider))
            .expect("1-char search should succeed");
        assert!(single.cacheable);
        assert_eq!(yahoo_only.yahoo_calls.get(), 1);
        assert_eq!(
            yahoo_only.gecko_calls.get(),
            0,
            "single-char query must skip GeckoTerminal DEX search"
        );
        let parsed: TickerSearchResponse = serde_json::from_str(&single.cached.body).unwrap();
        assert_eq!(parsed.results.len(), 1);
        assert_eq!(parsed.results[0].symbol, "V");

        // Multi-char query where GeckoTerminal fails (returns 429) still returns Yahoo results,
        // and intentionally marks `cacheable = false` so neither in-isolate nor edge caches store it.
        let degraded = block_on(execute_search_with_cache(
            "Visa",
            &cache.at(1_000),
            &provider,
        ))
        .expect("should degrade gracefully when GeckoTerminal fails");
        assert_eq!(degraded.cached.status, CacheStatus::Miss);
        assert!(!degraded.cacheable);
        assert_eq!(yahoo_only.gecko_calls.get(), 1);
        let parsed2: TickerSearchResponse = serde_json::from_str(&degraded.cached.body).unwrap();
        assert_eq!(parsed2.results.len(), 1);

        let retry = block_on(execute_search_with_cache(
            "Visa",
            &cache.at(1_060),
            &provider,
        ))
        .expect("degraded response should not have been cached");
        assert_eq!(retry.cached.status, CacheStatus::Miss);
        assert!(!retry.cacheable);
        assert_eq!(yahoo_only.gecko_calls.get(), 2);
    }
}
