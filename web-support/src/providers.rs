//! Transport-agnostic market-data and ticker-search clients powered by [`crate::http::HttpClient`].
//!
//! Shared identically between Cloudflare Workers WASM and the native Rust CLI/server so Yahoo
//! Finance failover, GeckoTerminal/DefiLlama pagination, and autocomplete fan-out live in one place.

use crate::http::{HttpClient, HttpRequest};
use crate::search::{
    TickerSearchResponse, encode_query_component, merge_search_results,
    parse_geckoterminal_search_pools_json, parse_yahoo_search_json,
};
use backtester_core::error::MarketDataError;
use backtester_core::market_data::PriceApi;
use backtester_core::models::{DailyBar, PriceSeries};
use backtester_core::onchain::{
    GeckoPoolTarget, GeckoTokenMeta, OnChainAsset, build_defillama_price_series,
    build_onchain_price_series, is_valid_coingecko_id, merge_onchain_bars, parse_canonical_onchain,
    parse_defillama_chart, parse_defillama_coingecko_id, parse_geckoterminal_ohlcv,
    parse_geckoterminal_single_pool, parse_geckoterminal_token_pools,
};
use backtester_core::yahoo_parse::{
    YAHOO_HOSTS, YAHOO_USER_AGENT, build_full_history_query, build_range_history_query,
    parse_yahoo_chart_json,
};
use futures_util::future::join;

pub const MAX_YAHOO_BODY_BYTES: usize = 10 * 1024 * 1024; // 10 MiB
pub const MAX_ONCHAIN_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
pub const MAX_SEARCH_BODY_BYTES: usize = 512 * 1024; // 512 KiB

const GECKOTERMINAL_BASE_URL: &str = "https://api.geckoterminal.com/api/v2";
const GECKOTERMINAL_SEARCH_BASE: &str = "https://api.geckoterminal.com/api/v2/search/pools";
const DEFILLAMA_CHART_BASE_URL: &str = "https://coins.llama.fi/chart";
const MAX_OHLCV_PAGES: usize = 6;
const OHLCV_PAGE_CONTINUE_MIN_CANDLES: usize = 150;
const DEFILLAMA_BACKFILL_SPAN_DAYS: usize = 500;
const MAX_DEFILLAMA_PAGES: usize = 3;
const DEFILLAMA_PAGE_CONTINUE_MIN_BARS: usize = 450;

/// Builds a Yahoo Finance v8 chart GET request for `host`, `symbol`, and `query`.
#[must_use]
pub fn build_yahoo_chart_request(host: &str, symbol: &str, query: &str) -> HttpRequest {
    let encoded_symbol = symbol.replace('^', "%5E");
    HttpRequest::get(
        format!("https://{host}/v8/finance/chart/{encoded_symbol}?{query}"),
        MAX_YAHOO_BODY_BYTES,
    )
    .with_header("User-Agent", YAHOO_USER_AGENT)
}

/// Builds a Yahoo Finance `/v1/finance/search` GET request with strict percent-encoding.
#[must_use]
pub fn build_yahoo_search_request(host: &str, query: &str) -> HttpRequest {
    let encoded = encode_query_component(query);
    HttpRequest::get(
        format!(
            "https://{host}/v1/finance/search?q={encoded}&quotesCount=12&newsCount=0&listsCount=0"
        ),
        MAX_SEARCH_BODY_BYTES,
    )
    .with_header("User-Agent", YAHOO_USER_AGENT)
}

/// Builds a GeckoTerminal `/api/v2/search/pools` GET request with strict percent-encoding.
#[must_use]
pub fn build_geckoterminal_search_request(query: &str) -> HttpRequest {
    let encoded = encode_query_component(query);
    HttpRequest::get(
        format!("{GECKOTERMINAL_SEARCH_BASE}?query={encoded}&page=1"),
        MAX_SEARCH_BODY_BYTES,
    )
}

enum StatusAction {
    Ok,
    RetryHost(String),
    Abort(MarketDataError),
}

fn classify_yahoo_status(host: &str, symbol: &str, status: u16, body: &str) -> StatusAction {
    if (200..300).contains(&status) {
        return StatusAction::Ok;
    }
    if status == 404 {
        return StatusAction::Abort(MarketDataError::NotFound {
            symbol: symbol.to_string(),
        });
    }
    if status == 429 {
        return StatusAction::Abort(MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: format!("Yahoo Finance rate limited (HTTP 429) on {host}"),
        });
    }
    StatusAction::RetryHost(format!(
        "Yahoo Finance returned HTTP {status}: {}",
        body.chars().take(200).collect::<String>()
    ))
}

/// Transport-agnostic Yahoo Finance [`PriceApi`] client with multi-host failover.
#[derive(Debug, Clone)]
pub struct YahooPriceClient<H> {
    pub http: H,
}

impl<H: HttpClient> YahooPriceClient<H> {
    #[must_use]
    pub const fn new(http: H) -> Self {
        Self { http }
    }

    async fn fetch_with_query(
        &self,
        symbol: &str,
        query: &str,
    ) -> Result<PriceSeries, MarketDataError> {
        let mut last_err = String::new();

        for host in YAHOO_HOSTS {
            let req = build_yahoo_chart_request(host, symbol, query);
            let resp = match self.http.get(req).await {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Network error fetching from {host}: {e}");
                    continue;
                }
            };

            match classify_yahoo_status(host, symbol, resp.status, &resp.body) {
                StatusAction::Ok => return Ok(parse_yahoo_chart_json(symbol, &resp.body)?),
                StatusAction::RetryHost(err) => last_err = err,
                StatusAction::Abort(err) => return Err(err),
            }
        }

        Err(MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: last_err,
        })
    }
}

impl<H: HttpClient> PriceApi for YahooPriceClient<H> {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let query = build_full_history_query(now_unix_secs);
        self.fetch_with_query(symbol, &query).await
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let query = build_range_history_query(period1_unix_secs, now_unix_secs);
        self.fetch_with_query(symbol, &query).await
    }
}

fn build_token_pools_request(asset: &OnChainAsset) -> HttpRequest {
    let net = asset.network.geckoterminal_id();
    HttpRequest::get(
        format!(
            "{GECKOTERMINAL_BASE_URL}/networks/{net}/tokens/{}/pools?page=1",
            asset.address
        ),
        MAX_ONCHAIN_BODY_BYTES,
    )
}

fn build_single_pool_request(asset: &OnChainAsset) -> HttpRequest {
    let net = asset.network.geckoterminal_id();
    HttpRequest::get(
        format!(
            "{GECKOTERMINAL_BASE_URL}/networks/{net}/pools/{}",
            asset.address
        ),
        MAX_ONCHAIN_BODY_BYTES,
    )
}

fn build_ohlcv_request(
    asset: &OnChainAsset,
    target: &GeckoPoolTarget,
    before_timestamp: Option<i64>,
) -> HttpRequest {
    let net = asset.network.geckoterminal_id();
    let side = target.token_side.as_query_param();
    let base_url = format!(
        "{GECKOTERMINAL_BASE_URL}/networks/{net}/pools/{}/ohlcv/day?aggregate=1&limit=1000&currency=usd&token={side}",
        target.pool_address
    );
    let url = match before_timestamp {
        Some(ts) => format!("{base_url}&before_timestamp={ts}"),
        None => base_url,
    };
    HttpRequest::get(url, MAX_ONCHAIN_BODY_BYTES)
}

fn build_defillama_backfill_request(coingecko_id: &str, end_ts: i64) -> Option<HttpRequest> {
    if !is_valid_coingecko_id(coingecko_id) {
        return None;
    }
    Some(HttpRequest::get(
        format!(
            "{DEFILLAMA_CHART_BASE_URL}/coingecko:{coingecko_id}?end={end_ts}&span={DEFILLAMA_BACKFILL_SPAN_DAYS}&period=1d"
        ),
        MAX_ONCHAIN_BODY_BYTES,
    ))
}

enum OnChainOutcome {
    Ok(String),
    NotFound,
    RateLimited(String),
    Error(String),
}

async fn get_onchain_json<H: HttpClient>(
    http: &H,
    provider: &str,
    req: HttpRequest,
) -> OnChainOutcome {
    match http.get(req).await {
        Ok(resp) if (200..300).contains(&resp.status) => OnChainOutcome::Ok(resp.body),
        Ok(resp) if resp.status == 404 => OnChainOutcome::NotFound,
        Ok(resp) if resp.status == 429 => {
            OnChainOutcome::RateLimited(format!("{provider} rate limited (HTTP 429)"))
        }
        Ok(resp) => OnChainOutcome::Error(format!("{provider} returned HTTP {}", resp.status)),
        Err(e) => OnChainOutcome::Error(format!("Network error fetching from {provider}: {e}")),
    }
}

async fn resolve_geckoterminal_pool<H: HttpClient>(
    http: &H,
    symbol: &str,
    asset: &OnChainAsset,
) -> Result<GeckoPoolTarget, MarketDataError> {
    match get_onchain_json(http, "GeckoTerminal", build_token_pools_request(asset)).await {
        OnChainOutcome::Ok(body) => {
            if let Some(target) = parse_geckoterminal_token_pools(symbol, asset, &body)? {
                return Ok(target);
            }
        }
        OnChainOutcome::NotFound => {}
        OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
            return Err(MarketDataError::Upstream {
                symbol: symbol.to_string(),
                detail,
            });
        }
    }

    match get_onchain_json(http, "GeckoTerminal", build_single_pool_request(asset)).await {
        OnChainOutcome::Ok(body) => parse_geckoterminal_single_pool(symbol, asset, &body)?
            .ok_or_else(|| MarketDataError::NotFound {
                symbol: symbol.to_string(),
            }),
        OnChainOutcome::NotFound => Err(MarketDataError::NotFound {
            symbol: symbol.to_string(),
        }),
        OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
            Err(MarketDataError::Upstream {
                symbol: symbol.to_string(),
                detail,
            })
        }
    }
}

/// Transport-agnostic GeckoTerminal [`PriceApi`] client for raw on-chain DEX token history.
///
/// Pre-inception DefiLlama backfilling is deliberately separated into [`DefiLlamaPriceClient`] so
/// raw DEX bars (`bars:{network}:{address}`) and raw DefiLlama bars (`bars:dl:coingecko:{id}`)
/// persist independently and can be toggled or re-spliced via [`backtester_core::catalog::AssetCatalog`].
#[derive(Debug, Clone)]
pub struct GeckoTerminalPriceClient<H> {
    pub http: H,
}

impl<H: HttpClient> GeckoTerminalPriceClient<H> {
    #[must_use]
    pub const fn new(http: H) -> Self {
        Self { http }
    }
}

impl<H: HttpClient> PriceApi for GeckoTerminalPriceClient<H> {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        _now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let Some(asset) = parse_canonical_onchain(symbol) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };

        let target = resolve_geckoterminal_pool(&self.http, symbol, &asset).await?;
        let mut all_primary_bars: Vec<DailyBar> = Vec::new();
        let mut token_meta = GeckoTokenMeta::default();
        let mut before_ts: Option<i64> = None;

        for page_idx in 0..MAX_OHLCV_PAGES {
            let req = build_ohlcv_request(&asset, &target, before_ts);
            let body = match get_onchain_json(&self.http, "GeckoTerminal", req).await {
                OnChainOutcome::Ok(body) => body,
                OnChainOutcome::NotFound if page_idx == 0 => {
                    return Err(MarketDataError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
                OnChainOutcome::NotFound => break,
                OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
                    if !all_primary_bars.is_empty() {
                        break;
                    }
                    return Err(MarketDataError::Upstream {
                        symbol: symbol.to_string(),
                        detail,
                    });
                }
            };

            let page = parse_geckoterminal_ohlcv(symbol, &asset, &body)?;
            if page_idx == 0 {
                token_meta = page.token_meta;
            }
            let page_earliest = page.earliest_timestamp;
            all_primary_bars.extend(page.bars);

            if page.raw_candle_count < OHLCV_PAGE_CONTINUE_MIN_CANDLES {
                break;
            }
            let Some(next_before) = page_earliest else {
                break;
            };
            if before_ts.is_some_and(|prev| next_before >= prev) {
                break;
            }
            before_ts = Some(next_before);
        }

        let merged = merge_onchain_bars(all_primary_bars, Vec::new());
        Ok(build_onchain_price_series(&asset, &token_meta, merged)?)
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        _period1_unix_secs: i64,
        _now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let Some(asset) = parse_canonical_onchain(symbol) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };
        let target = resolve_geckoterminal_pool(&self.http, symbol, &asset).await?;
        let req = build_ohlcv_request(&asset, &target, None);
        let body = match get_onchain_json(&self.http, "GeckoTerminal", req).await {
            OnChainOutcome::Ok(body) => body,
            OnChainOutcome::NotFound => {
                return Err(MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
            OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
                return Err(MarketDataError::Upstream {
                    symbol: symbol.to_string(),
                    detail,
                });
            }
        };
        let page = parse_geckoterminal_ohlcv(symbol, &asset, &body)?;
        let merged = merge_onchain_bars(page.bars, Vec::new());
        Ok(build_onchain_price_series(
            &asset,
            &page.token_meta,
            merged,
        )?)
    }
}

/// Transport-agnostic DefiLlama [`PriceApi`] client for direct `dl:coingecko:<id>` price feeds.
#[derive(Debug, Clone)]
pub struct DefiLlamaPriceClient<H> {
    pub http: H,
}

impl<H: HttpClient> DefiLlamaPriceClient<H> {
    #[must_use]
    pub const fn new(http: H) -> Self {
        Self { http }
    }
}

impl<H: HttpClient> PriceApi for DefiLlamaPriceClient<H> {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let Some(cg_id) = parse_defillama_coingecko_id(symbol) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };

        let mut all_bars: Vec<DailyBar> = Vec::new();
        let mut end_ts = now_unix_secs;
        for page_idx in 0..MAX_DEFILLAMA_PAGES {
            let Some(req) = build_defillama_backfill_request(cg_id, end_ts) else {
                return Err(MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                });
            };
            let body = match get_onchain_json(&self.http, "DefiLlama", req).await {
                OnChainOutcome::Ok(body) => body,
                OnChainOutcome::NotFound if page_idx == 0 => {
                    return Err(MarketDataError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
                OnChainOutcome::NotFound => break,
                OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
                    if !all_bars.is_empty() {
                        break;
                    }
                    return Err(MarketDataError::Upstream {
                        symbol: symbol.to_string(),
                        detail,
                    });
                }
            };

            let page = parse_defillama_chart(symbol, cg_id, &body)?;
            let count = page.bars.len();
            all_bars.extend(page.bars);
            if count < DEFILLAMA_PAGE_CONTINUE_MIN_BARS {
                break;
            }
            let Some(next_end) = page.earliest_timestamp else {
                break;
            };
            if next_end >= end_ts {
                break;
            }
            end_ts = next_end;
        }

        let deduped = merge_onchain_bars(Vec::new(), all_bars);
        if deduped.is_empty() {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        }
        Ok(build_defillama_price_series(symbol, cg_id, deduped)?)
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        _period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let Some(cg_id) = parse_defillama_coingecko_id(symbol) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };
        let Some(req) = build_defillama_backfill_request(cg_id, now_unix_secs) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };
        let body = match get_onchain_json(&self.http, "DefiLlama", req).await {
            OnChainOutcome::Ok(body) => body,
            OnChainOutcome::NotFound => {
                return Err(MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
            OnChainOutcome::RateLimited(detail) | OnChainOutcome::Error(detail) => {
                return Err(MarketDataError::Upstream {
                    symbol: symbol.to_string(),
                    detail,
                });
            }
        };
        let page = parse_defillama_chart(symbol, cg_id, &body)?;
        let deduped = merge_onchain_bars(Vec::new(), page.bars);
        if deduped.is_empty() {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        }
        Ok(build_defillama_price_series(symbol, cg_id, deduped)?)
    }
}

/// Composite [`PriceApi`] routing `dl:coingecko:<id>` to `defillama`, canonical
/// `{network}:{address}` on-chain symbols to `onchain`, and traditional symbols to `yahoo`.
#[derive(Debug, Clone)]
pub struct CompositePriceApi<Y, O, D> {
    pub yahoo: Y,
    pub onchain: O,
    pub defillama: D,
}

impl<H: HttpClient + Clone>
    CompositePriceApi<YahooPriceClient<H>, GeckoTerminalPriceClient<H>, DefiLlamaPriceClient<H>>
{
    /// Builds a standard Yahoo + GeckoTerminal + DefiLlama composite client backed by a shared [`HttpClient`].
    #[must_use]
    pub fn from_http(http: H) -> Self {
        Self {
            yahoo: YahooPriceClient::new(http.clone()),
            onchain: GeckoTerminalPriceClient::new(http.clone()),
            defillama: DefiLlamaPriceClient::new(http),
        }
    }
}

impl<Y: PriceApi, O: PriceApi, D: PriceApi> PriceApi for CompositePriceApi<Y, O, D> {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        if parse_defillama_coingecko_id(symbol).is_some() {
            self.defillama
                .fetch_full_history(symbol, now_unix_secs)
                .await
        } else if parse_canonical_onchain(symbol).is_some() {
            self.onchain.fetch_full_history(symbol, now_unix_secs).await
        } else {
            self.yahoo.fetch_full_history(symbol, now_unix_secs).await
        }
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        if parse_defillama_coingecko_id(symbol).is_some() {
            self.defillama
                .fetch_range(symbol, period1_unix_secs, now_unix_secs)
                .await
        } else if parse_canonical_onchain(symbol).is_some() {
            self.onchain
                .fetch_range(symbol, period1_unix_secs, now_unix_secs)
                .await
        } else {
            self.yahoo
                .fetch_range(symbol, period1_unix_secs, now_unix_secs)
                .await
        }
    }
}

/// Outcome of a ticker autocomplete fan-out across Yahoo Finance and GeckoTerminal.
#[derive(Debug, Clone)]
pub struct SearchFetchResult {
    pub response: TickerSearchResponse,
    /// `true` only when every queried provider returned HTTP 2xx, so callers avoid caching
    /// degraded/partial results on transient upstream 429s or timeouts.
    pub all_queried_succeeded: bool,
}

/// Transport-agnostic autocomplete provider fanning out to Yahoo Finance (with host failover)
/// and GeckoTerminal in parallel.
#[derive(Debug, Clone)]
pub struct SearchProvider<H> {
    pub http: H,
}

impl<H: HttpClient> SearchProvider<H> {
    #[must_use]
    pub const fn new(http: H) -> Self {
        Self { http }
    }

    async fn fetch_yahoo_search(&self, query: &str) -> Option<String> {
        for host in YAHOO_HOSTS {
            let req = build_yahoo_search_request(host, query);
            match self.http.get(req).await {
                Ok(resp) if (200..300).contains(&resp.status) => return Some(resp.body),
                Ok(resp) if resp.status == 429 => return None,
                _ => continue,
            }
        }
        None
    }

    async fn fetch_gecko_search(&self, query: &str) -> Option<String> {
        let req = build_geckoterminal_search_request(query);
        match self.http.get(req).await {
            Ok(resp) if (200..300).contains(&resp.status) => Some(resp.body),
            _ => None,
        }
    }

    /// Queries Yahoo Finance and (for `query.len() >= 2`) GeckoTerminal in parallel, merging and
    /// ranking results deterministically.
    pub async fn search(&self, normalized_query: &str) -> SearchFetchResult {
        let should_query_dex = normalized_query.len() >= 2;
        let (yahoo_body, gecko_body) = if should_query_dex {
            join(
                self.fetch_yahoo_search(normalized_query),
                self.fetch_gecko_search(normalized_query),
            )
            .await
        } else {
            (self.fetch_yahoo_search(normalized_query).await, None)
        };

        let yahoo_results = yahoo_body
            .as_deref()
            .map(parse_yahoo_search_json)
            .unwrap_or_default();
        let onchain_results = gecko_body
            .as_deref()
            .map(parse_geckoterminal_search_pools_json)
            .unwrap_or_default();

        let all_queried_succeeded =
            yahoo_body.is_some() && (!should_query_dex || gecko_body.is_some());

        SearchFetchResult {
            response: TickerSearchResponse {
                results: merge_search_results(normalized_query, yahoo_results, onchain_results),
                query: normalized_query.to_string(),
            },
            all_queried_succeeded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use futures_util::FutureExt;
    use std::cell::RefCell;
    use std::task::{Context, Poll, Waker};

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut fut = std::pin::pin!(future);
        match fut.poll_unpin(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("test future yielded Pending"),
        }
    }

    struct StubHttp {
        handler: Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, String>>,
        seen_urls: RefCell<Vec<String>>,
    }

    impl HttpClient for &StubHttp {
        async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
            self.seen_urls.borrow_mut().push(req.url.clone());
            (self.handler)(&req)
        }
    }

    #[test]
    fn yahoo_client_fails_over_to_second_host_and_short_circuits_404() {
        let yahoo_ok = r#"{
            "chart": {
                "result": [{
                    "meta": { "longName": "SPDR S&P 500", "currency": "USD", "gmtoffset": 0 },
                    "timestamp": [1704153600, 1704240000],
                    "indicators": {
                        "quote": [{ "close": [470.0, 472.0] }],
                        "adjclose": [{ "adjclose": [470.0, 472.0] }]
                    }
                }],
                "error": null
            }
        }"#;

        let failover_http = StubHttp {
            handler: Box::new(move |req| {
                if req.url.contains(YAHOO_HOSTS[0]) {
                    Ok(HttpResponse {
                        status: 503,
                        body: "unavailable".to_string(),
                    })
                } else {
                    Ok(HttpResponse {
                        status: 200,
                        body: yahoo_ok.to_string(),
                    })
                }
            }),
            seen_urls: RefCell::new(Vec::new()),
        };

        let client = YahooPriceClient::new(&failover_http);
        let series = block_on(client.fetch_full_history("SPY", 1_710_000_000)).unwrap();
        assert_eq!(series.bars.len(), 2);
        assert_eq!(failover_http.seen_urls.borrow().len(), 2);
        assert!(failover_http.seen_urls.borrow()[0].contains("events=div,split"));

        let not_found_http = StubHttp {
            handler: Box::new(|_| {
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                })
            }),
            seen_urls: RefCell::new(Vec::new()),
        };
        let err = block_on(YahooPriceClient::new(&not_found_http).fetch_full_history("NOPE", 0))
            .unwrap_err();
        assert!(matches!(err, MarketDataError::NotFound { ref symbol } if symbol == "NOPE"));
        assert_eq!(
            not_found_http.seen_urls.borrow().len(),
            1,
            "404 must short-circuit without retrying host 2"
        );
    }

    #[test]
    fn search_provider_fails_over_yahoo_host_and_skips_dex_on_single_char() {
        let yahoo_search_ok = r#"{
            "quotes": [{ "symbol": "V", "shortname": "Visa Inc.", "quoteType": "EQUITY", "exchDisp": "NYSE" }]
        }"#;
        let http = StubHttp {
            handler: Box::new(move |req| {
                if req.url.contains(YAHOO_HOSTS[0]) {
                    Ok(HttpResponse {
                        status: 502,
                        body: String::new(),
                    })
                } else if req.url.contains(YAHOO_HOSTS[1]) {
                    Ok(HttpResponse {
                        status: 200,
                        body: yahoo_search_ok.to_string(),
                    })
                } else {
                    panic!(
                        "unexpected GeckoTerminal call for 1-char query: {}",
                        req.url
                    );
                }
            }),
            seen_urls: RefCell::new(Vec::new()),
        };

        let out = block_on(SearchProvider::new(&http).search("V"));
        assert!(out.all_queried_succeeded);
        assert_eq!(out.response.results.len(), 1);
        assert_eq!(out.response.results[0].symbol, "V");
        assert_eq!(http.seen_urls.borrow().len(), 2);
    }

    struct RecordingPriceApi {
        calls: RefCell<Vec<String>>,
    }

    impl RecordingPriceApi {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PriceApi for RecordingPriceApi {
        async fn fetch_full_history(
            &self,
            symbol: &str,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            self.calls.borrow_mut().push(symbol.to_string());
            Ok(PriceSeries::new(
                symbol,
                None,
                Some("USD".to_string()),
                vec![
                    DailyBar {
                        date: "2026-05-08".to_string(),
                        close: 1.0,
                        adj_close: 1.0,
                    },
                    DailyBar {
                        date: "2026-05-09".to_string(),
                        close: 1.1,
                        adj_close: 1.1,
                    },
                ],
                0,
            ))
        }
    }

    #[test]
    fn composite_price_api_routes_onchain_symbols_separately_from_yahoo_tickers() {
        let composite = CompositePriceApi {
            yahoo: RecordingPriceApi::new(),
            onchain: RecordingPriceApi::new(),
            defillama: RecordingPriceApi::new(),
        };

        block_on(async {
            composite
                .fetch_full_history("SPY", 1_797_000_000)
                .await
                .expect("yahoo SPY");
            composite
                .fetch_full_history("BTC-USD", 1_797_000_000)
                .await
                .expect("yahoo BTC-USD");
            composite
                .fetch_full_history(
                    "base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3",
                    1_797_000_000,
                )
                .await
                .expect("onchain base token");
            composite
                .fetch_full_history(
                    "solana:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                    1_797_000_000,
                )
                .await
                .expect("onchain solana token");
            composite
                .fetch_full_history(
                    "robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca",
                    1_797_000_000,
                )
                .await
                .expect("onchain robinhood token");
            composite
                .fetch_full_history("dl:coingecko:bitcoin", 1_797_000_000)
                .await
                .expect("defillama bitcoin");
        });

        assert_eq!(
            *composite.defillama.calls.borrow(),
            vec!["dl:coingecko:bitcoin".to_string()]
        );

        assert_eq!(*composite.yahoo.calls.borrow(), vec!["SPY", "BTC-USD"]);
        assert_eq!(
            *composite.onchain.calls.borrow(),
            vec![
                "base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3",
                "solana:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                "robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca",
            ]
        );
    }

    struct SharedEventLog {
        events: RefCell<Vec<String>>,
    }

    impl SharedEventLog {
        fn new() -> Self {
            Self {
                events: RefCell::new(Vec::new()),
            }
        }

        fn push(&self, entry: impl Into<String>) {
            self.events.borrow_mut().push(entry.into());
        }

        fn snapshot(&self) -> Vec<String> {
            self.events.borrow().clone()
        }
    }

    struct MapHttp<'a> {
        responses: std::collections::HashMap<String, String>,
        log: &'a SharedEventLog,
        urls: RefCell<Vec<String>>,
    }

    impl<'a> MapHttp<'a> {
        fn new(log: &'a SharedEventLog, entries: &[(&str, &str)]) -> Self {
            Self {
                responses: entries
                    .iter()
                    .map(|(url, body)| ((*url).to_string(), (*body).to_string()))
                    .collect(),
                log,
                urls: RefCell::new(Vec::new()),
            }
        }

        fn count_matching(&self, needle: &str) -> usize {
            self.urls
                .borrow()
                .iter()
                .filter(|u| u.contains(needle))
                .count()
        }
    }

    impl HttpClient for &MapHttp<'_> {
        async fn get(&self, req: HttpRequest) -> Result<HttpResponse, String> {
            self.log.push(format!("http:{}", req.url));
            self.urls.borrow_mut().push(req.url.clone());
            match self.responses.get(&req.url) {
                Some(body) => Ok(HttpResponse {
                    status: 200,
                    body: body.clone(),
                }),
                None => Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                }),
            }
        }
    }

    struct RecordingDataStore<'a> {
        series: RefCell<std::collections::HashMap<String, PriceSeries>>,
        missing: RefCell<std::collections::HashSet<String>>,
        log: &'a SharedEventLog,
    }

    impl<'a> RecordingDataStore<'a> {
        fn new(log: &'a SharedEventLog) -> Self {
            Self {
                series: RefCell::new(std::collections::HashMap::new()),
                missing: RefCell::new(std::collections::HashSet::new()),
                log,
            }
        }
    }

    impl backtester_core::market_data::DataStore for RecordingDataStore<'_> {
        async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
            self.log.push(format!("store:get:{symbol}"));
            Ok(self.series.borrow().get(symbol).cloned())
        }

        async fn save_ticker(
            &self,
            series: &PriceSeries,
            synced_at: i64,
        ) -> Result<backtester_core::models::TickerMetadata, MarketDataError> {
            let symbol = &series.metadata.symbol;
            self.log.push(format!("store:put:{symbol}"));
            let meta = backtester_core::models::TickerMetadata::from_bars(
                symbol,
                series.metadata.name.clone(),
                series.metadata.currency.clone(),
                &series.bars,
                synced_at,
            )
            .with_coingecko_id(series.metadata.coingecko_id.clone());
            let stored = PriceSeries {
                metadata: meta.clone(),
                bars: series.bars.clone(),
                dividends: series.dividends.clone(),
                splits: series.splits.clone(),
            };
            self.series.borrow_mut().insert(symbol.clone(), stored);
            Ok(meta)
        }

        async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
            self.log.push(format!("store:is_missing:{symbol}"));
            Ok(self.missing.borrow().contains(symbol))
        }

        async fn mark_missing(&self, symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
            self.log.push(format!("store:mark_missing:{symbol}"));
            self.missing.borrow_mut().insert(symbol.to_string());
            Ok(())
        }
    }

    #[test]
    fn onchain_load_checks_store_first_fetches_geckoterminal_and_defillama_on_miss_and_serves_store_on_repeat()
     {
        use backtester_core::market_data::MarketData;
        use backtester_core::models::DataOrigin;

        let drv_addr = "0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083";
        let drv_symbol = format!("base:{drv_addr}");
        let pool_addr = "0x1111111111111111111111111111111111111111";

        let pools_url = format!(
            "https://api.geckoterminal.com/api/v2/networks/base/tokens/{drv_addr}/pools?page=1"
        );
        let ohlcv_url = format!(
            "https://api.geckoterminal.com/api/v2/networks/base/pools/{pool_addr}/ohlcv/day?aggregate=1&limit=1000&currency=usd&token=base"
        );
        let llama_url =
            "https://coins.llama.fi/chart/coingecko:derive?end=1797000000&span=500&period=1d";

        let pools_json = format!(
            r#"{{
              "data": [{{
                "attributes": {{ "address": "{pool_addr}", "volume_usd": {{ "h24": "50000" }} }},
                "relationships": {{
                  "base_token": {{ "data": {{ "id": "base_{drv_addr}" }} }},
                  "quote_token": {{ "data": {{ "id": "base_0x4200000000000000000000000000000000000006" }} }}
                }}
              }}]
            }}"#
        );
        let ohlcv_json = format!(
            r#"{{
              "data": {{
                "attributes": {{
                  "ohlcv_list": [
                    [1791849600, 0.50, 0.55, 0.49, 0.52, 10000.0],
                    [1791763200, 0.48, 0.51, 0.47, 0.50, 9000.0]
                  ]
                }}
              }},
              "meta": {{
                "base": {{
                  "name": "Derive",
                  "symbol": "DRV",
                  "coingecko_coin_id": "derive",
                  "address": "{drv_addr}"
                }}
              }}
            }}"#
        );
        let llama_json = r#"{
          "coins": {
            "coingecko:derive": {
              "prices": [
                { "timestamp": 1736899200, "price": 0.25 },
                { "timestamp": 1791763200, "price": 0.99 }
              ]
            }
          }
        }"#;

        let log = SharedEventLog::new();
        let stub_http = MapHttp::new(
            &log,
            &[
                (&pools_url, &pools_json),
                (&ohlcv_url, &ohlcv_json),
                (llama_url, llama_json),
            ],
        );
        let store = RecordingDataStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingPriceApi::new(),
            onchain: GeckoTerminalPriceClient::new(&stub_http),
            defillama: DefiLlamaPriceClient::new(&stub_http),
        };

        let tickers = vec![drv_symbol.clone()];
        let first = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_000))
            .expect("first on-chain load should succeed");

        let first_events = log.snapshot();
        assert_eq!(first_events[0], format!("store:get:{drv_symbol}"));
        assert_eq!(first_events[1], format!("store:is_missing:{drv_symbol}"));
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 2);
        assert_eq!(stub_http.count_matching("coins.llama.fi"), 1);
        assert!(api.yahoo.calls.borrow().is_empty());
        assert!(first_events.contains(&format!("store:put:{drv_symbol}")));
        assert!(first_events.contains(&"store:put:dl:coingecko:derive".to_string()));

        let cov = first
            .coverage_by_ticker
            .get(&drv_symbol)
            .expect("coverage entry");
        assert_eq!(cov.origin, DataOrigin::Upstream);
        assert_eq!(cov.name.as_deref(), Some("DRV (Base)"));
        assert_eq!(cov.first_date, "2025-01-15");
        assert_eq!(cov.last_date, "2026-10-13");
        assert_eq!(cov.total_rows, 3);
        assert_eq!(
            cov.proxy_ticker.as_deref(),
            Some("DefiLlama (derive) pre-2026-10-12")
        );
        let bars = first.bars_by_ticker.get(&drv_symbol).expect("bars");
        assert!((bars[0].close - (0.25 * (0.50 / 0.99))).abs() < 1e-12);
        assert!((bars[1].close - 0.50).abs() < 1e-12);

        let second = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_060))
            .expect("second on-chain load should hit store");
        assert_eq!(
            second.coverage_by_ticker.get(&drv_symbol).unwrap().origin,
            DataOrigin::Cache
        );
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 2);
        assert_eq!(stub_http.count_matching("coins.llama.fi"), 1);
    }

    #[test]
    fn onchain_pasted_pool_address_falls_back_to_single_pool_lookup_and_caches() {
        use backtester_core::market_data::MarketData;
        use backtester_core::models::DataOrigin;

        let pool_addr = "0x135bb6b7f4480cc698b0483182e780253db19f87";
        let symbol = format!("base:{pool_addr}");
        let single_pool_url =
            format!("https://api.geckoterminal.com/api/v2/networks/base/pools/{pool_addr}");
        let ohlcv_url = format!(
            "https://api.geckoterminal.com/api/v2/networks/base/pools/{pool_addr}/ohlcv/day?aggregate=1&limit=1000&currency=usd&token=base"
        );
        let single_pool_json =
            format!(r#"{{ "data": {{ "attributes": {{ "address": "{pool_addr}" }} }} }}"#);
        let ohlcv_json = r#"{
          "data": {
            "attributes": {
              "ohlcv_list": [
                [1797033600, 0.0000022, 0.0000024, 0.0000021, 0.00000236, 1500.0],
                [1796947200, 0.0000021, 0.0000023, 0.0000020, 0.00000220, 1200.0]
              ]
            }
          },
          "meta": {
            "base": { "name": "Blocktronics", "symbol": "BLOCKTRONICS" }
          }
        }"#;

        let log = SharedEventLog::new();
        let stub_http = MapHttp::new(
            &log,
            &[
                (&single_pool_url, &single_pool_json),
                (&ohlcv_url, ohlcv_json),
            ],
        );
        let store = RecordingDataStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingPriceApi::new(),
            onchain: GeckoTerminalPriceClient::new(&stub_http),
            defillama: DefiLlamaPriceClient::new(&stub_http),
        };

        let tickers = vec![symbol.clone()];
        let first = block_on(MarketData::load(&tickers, &api, &store, 1_797_033_600))
            .expect("pasted pool address should resolve via /pools/{addr}");
        assert_eq!(
            first
                .coverage_by_ticker
                .get(&symbol)
                .unwrap()
                .name
                .as_deref(),
            Some("BLOCKTRONICS (Base)")
        );
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 3);

        let second = block_on(MarketData::load(&tickers, &api, &store, 1_797_033_660))
            .expect("second load must hit store");
        assert_eq!(
            second.coverage_by_ticker.get(&symbol).unwrap().origin,
            DataOrigin::Cache
        );
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 3);
    }

    #[test]
    fn onchain_404_negatively_caches_in_store_so_repeat_lookup_skips_geckoterminal() {
        use backtester_core::market_data::MarketData;

        let missing_symbol = "base:0xdeaddeaddeaddeaddeaddeaddeaddeaddeaddead".to_string();
        let log = SharedEventLog::new();
        let stub_http = MapHttp::new(&log, &[]);
        let store = RecordingDataStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingPriceApi::new(),
            onchain: GeckoTerminalPriceClient::new(&stub_http),
            defillama: DefiLlamaPriceClient::new(&stub_http),
        };

        let tickers = vec![missing_symbol.clone()];
        let first_err = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_000))
            .expect_err("unknown on-chain address must return NotFound");
        assert!(matches!(first_err, MarketDataError::NotFound { .. }));
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 2);
        assert!(
            log.snapshot()
                .contains(&format!("store:mark_missing:{missing_symbol}"))
        );

        let second_err = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_060))
            .expect_err("repeat lookup must still return NotFound from negative cache");
        assert!(matches!(second_err, MarketDataError::NotFound { .. }));
        assert_eq!(stub_http.count_matching("api.geckoterminal.com"), 2);
    }

    #[test]
    fn defillama_empty_coins_returns_not_found_and_negatively_caches() {
        use backtester_core::market_data::MarketData;

        let symbol = "dl:coingecko:nonexistent-coin-xyz".to_string();
        let log = SharedEventLog::new();
        let stub_http = MapHttp::new(
            &log,
            &[(
                "coins.llama.fi/chart/coingecko:nonexistent-coin-xyz",
                r#"{"coins":{}}"#,
            )],
        );
        let store = RecordingDataStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingPriceApi::new(),
            onchain: GeckoTerminalPriceClient::new(&stub_http),
            defillama: DefiLlamaPriceClient::new(&stub_http),
        };

        let tickers = vec![symbol.clone()];
        let first_err = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_000))
            .expect_err("empty DefiLlama coins response must return NotFound");
        assert!(matches!(first_err, MarketDataError::NotFound { .. }));
        assert_eq!(stub_http.count_matching("coins.llama.fi"), 1);
        assert!(
            log.snapshot()
                .contains(&format!("store:mark_missing:{symbol}"))
        );

        let second_err = block_on(MarketData::load(&tickers, &api, &store, 1_797_000_060))
            .expect_err("repeat lookup must hit negative cache");
        assert!(matches!(second_err, MarketDataError::NotFound { .. }));
        assert_eq!(stub_http.count_matching("coins.llama.fi"), 1);
    }
}
