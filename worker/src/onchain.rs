//! On-chain crypto [`PriceApi`] adapter backed by GeckoTerminal v2 (primary pool discovery +
//! paginated daily OHLCV) and DefiLlama `coins.llama.fi` (best-effort pre-pool backfill), plus
//! [`CompositePriceApi`] to route standard tickers to Yahoo Finance and `{network}:{address}`
//! assets on-chain.

use backtester_core::error::MarketDataError;
use backtester_core::market_data::PriceApi;
use backtester_core::models::{DailyBar, PriceSeries};
use backtester_core::onchain::{
    GeckoPoolTarget, GeckoTokenMeta, OnChainAsset, build_onchain_price_series,
    is_valid_coingecko_id, merge_onchain_bars, parse_canonical_onchain, parse_defillama_chart,
    parse_geckoterminal_ohlcv, parse_geckoterminal_single_pool, parse_geckoterminal_token_pools,
};
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect, console_log};

const GECKOTERMINAL_BASE_URL: &str = "https://api.geckoterminal.com/api/v2";
const DEFILLAMA_CHART_BASE_URL: &str = "https://coins.llama.fi/chart";
const MAX_ONCHAIN_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
/// Maximum number of backward OHLCV pagination pages per token fetch (~3 years at ~180 bars/page),
/// bounding subrequests per Worker invocation.
const MAX_OHLCV_PAGES: usize = 6;
/// GeckoTerminal free tier returns ~180 daily candles per page; stop paginating once a page is
/// shorter than this threshold (pool creation reached).
const OHLCV_PAGE_CONTINUE_MIN_CANDLES: usize = 150;
/// Maximum DefiLlama daily backfill points per request (DefiLlama hard cap is 500).
const DEFILLAMA_BACKFILL_SPAN_DAYS: usize = 500;
/// Maximum DefiLlama backward pagination pages per token (~4.1 years at 500 days/page).
const MAX_DEFILLAMA_PAGES: usize = 3;
/// Stop paginating DefiLlama early once a page returns fewer than this many bars.
const DEFILLAMA_PAGE_CONTINUE_MIN_BARS: usize = 450;

struct UpstreamRequestSpec {
    url: String,
    method: Method,
    headers: [(&'static str, &'static str); 1],
    redirect: RequestRedirect,
}

impl UpstreamRequestSpec {
    fn get_json(url: String) -> Self {
        Self {
            url,
            method: Method::Get,
            headers: [("Accept", "application/json")],
            // `workerd` supports `follow` and `manual` redirects (`error` throws TypeError).
            // `Manual` prevents following redirects; any 3xx status is rejected below.
            redirect: RequestRedirect::Manual,
        }
    }

    fn into_worker_request(self, symbol: &str) -> Result<Request, MarketDataError> {
        let headers = Headers::new();
        for (name, value) in self.headers {
            let _ = headers.set(name, value);
        }

        let mut init = RequestInit::new();
        init.with_method(self.method)
            .with_headers(headers)
            .with_redirect(self.redirect);

        Request::new_with_init(&self.url, &init).map_err(|e| MarketDataError::Upstream {
            symbol: symbol.to_string(),
            detail: format!("Failed to create on-chain API request: {e}"),
        })
    }
}

fn build_token_pools_spec(asset: &OnChainAsset) -> UpstreamRequestSpec {
    let net = asset.network.geckoterminal_id();
    UpstreamRequestSpec::get_json(format!(
        "{GECKOTERMINAL_BASE_URL}/networks/{net}/tokens/{}/pools?page=1",
        asset.address
    ))
}

fn build_single_pool_spec(asset: &OnChainAsset) -> UpstreamRequestSpec {
    let net = asset.network.geckoterminal_id();
    UpstreamRequestSpec::get_json(format!(
        "{GECKOTERMINAL_BASE_URL}/networks/{net}/pools/{}",
        asset.address
    ))
}

fn build_ohlcv_spec(
    asset: &OnChainAsset,
    target: &GeckoPoolTarget,
    before_timestamp: Option<i64>,
) -> UpstreamRequestSpec {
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
    UpstreamRequestSpec::get_json(url)
}

fn build_defillama_backfill_spec(coingecko_id: &str, end_ts: i64) -> Option<UpstreamRequestSpec> {
    if !is_valid_coingecko_id(coingecko_id) {
        return None;
    }
    Some(UpstreamRequestSpec::get_json(format!(
        "{DEFILLAMA_CHART_BASE_URL}/coingecko:{coingecko_id}?end={end_ts}&span={DEFILLAMA_BACKFILL_SPAN_DAYS}&period=1d"
    )))
}

enum HttpOutcome {
    Ok(String),
    NotFound,
    RateLimited(String),
    Error(String),
}

async fn fetch_json_bounded(
    provider: &str,
    symbol: &str,
    spec: UpstreamRequestSpec,
) -> Result<HttpOutcome, MarketDataError> {
    let req = spec.into_worker_request(symbol)?;
    let mut resp = match Fetch::Request(req).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(HttpOutcome::Error(format!(
                "Network error fetching from {provider}: {e}"
            )));
        }
    };

    let status = resp.status_code();
    if status == 404 {
        return Ok(HttpOutcome::NotFound);
    }
    if status == 429 {
        return Ok(HttpOutcome::RateLimited(format!(
            "{provider} rate limited (HTTP 429)"
        )));
    }
    if !(200..300).contains(&status) {
        return Ok(HttpOutcome::Error(format!(
            "{provider} returned HTTP {status}"
        )));
    }

    if crate::content_length_exceeds(resp.headers(), MAX_ONCHAIN_BODY_BYTES) {
        return Ok(HttpOutcome::Error(format!(
            "{provider} response exceeded size limit"
        )));
    }
    let stream = match resp.stream() {
        Ok(s) => s,
        Err(e) => {
            return Ok(HttpOutcome::Error(format!(
                "Failed to read {provider} response stream: {e}"
            )));
        }
    };
    let bytes = match crate::read_bounded_stream(stream, MAX_ONCHAIN_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(crate::BoundedReadError::TooLarge) => {
            return Ok(HttpOutcome::Error(format!(
                "{provider} response exceeded size limit"
            )));
        }
        Err(crate::BoundedReadError::Io(e)) => {
            return Ok(HttpOutcome::Error(format!(
                "Failed to read {provider} response body: {e}"
            )));
        }
    };
    match String::from_utf8(bytes) {
        Ok(text) => Ok(HttpOutcome::Ok(text)),
        Err(e) => Ok(HttpOutcome::Error(format!(
            "{provider} response was not valid UTF-8: {e}"
        ))),
    }
}

async fn resolve_geckoterminal_pool(
    symbol: &str,
    asset: &OnChainAsset,
) -> Result<GeckoPoolTarget, MarketDataError> {
    // 1. Try token -> pools lookup (handles standard token contract addresses)
    match fetch_json_bounded("GeckoTerminal", symbol, build_token_pools_spec(asset)).await? {
        HttpOutcome::Ok(body) => {
            if let Some(target) = parse_geckoterminal_token_pools(symbol, asset, &body)? {
                return Ok(target);
            }
        }
        HttpOutcome::NotFound => {}
        HttpOutcome::RateLimited(detail) | HttpOutcome::Error(detail) => {
            return Err(MarketDataError::Upstream {
                symbol: symbol.to_string(),
                detail,
            });
        }
    }

    // 2. Fallback to direct pool lookup (handles pasted DexScreener/GeckoTerminal pool addresses
    //    and 32-byte Uniswap v4 pool IDs)
    match fetch_json_bounded("GeckoTerminal", symbol, build_single_pool_spec(asset)).await? {
        HttpOutcome::Ok(body) => {
            parse_geckoterminal_single_pool(symbol, asset, &body)?.ok_or_else(|| {
                MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                }
            })
        }
        HttpOutcome::NotFound => Err(MarketDataError::NotFound {
            symbol: symbol.to_string(),
        }),
        HttpOutcome::RateLimited(detail) | HttpOutcome::Error(detail) => {
            Err(MarketDataError::Upstream {
                symbol: symbol.to_string(),
                detail,
            })
        }
    }
}

/// Upstream [`PriceApi`] client fetching daily USD history for `{network}:{address}` on-chain
/// tokens via GeckoTerminal v2 (with best-effort DefiLlama pre-pool backfill).
pub struct GeckoTerminalApi;

impl PriceApi for GeckoTerminalApi {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let Some(asset) = parse_canonical_onchain(symbol) else {
            return Err(MarketDataError::NotFound {
                symbol: symbol.to_string(),
            });
        };

        console_log!(
            "{}",
            serde_json::json!({
                "event": "onchain_cache_miss_fetch",
                "symbol": symbol,
                "network": asset.network.canonical_slug(),
            })
        );

        let target = resolve_geckoterminal_pool(symbol, &asset).await?;
        let mut all_primary_bars: Vec<DailyBar> = Vec::new();
        let mut token_meta = GeckoTokenMeta::default();
        let mut before_ts: Option<i64> = None;
        let mut earliest_primary_ts: Option<i64> = None;

        for page_idx in 0..MAX_OHLCV_PAGES {
            let spec = build_ohlcv_spec(&asset, &target, before_ts);
            let body = match fetch_json_bounded("GeckoTerminal", symbol, spec).await? {
                HttpOutcome::Ok(body) => body,
                HttpOutcome::NotFound if page_idx == 0 => {
                    return Err(MarketDataError::NotFound {
                        symbol: symbol.to_string(),
                    });
                }
                HttpOutcome::NotFound => break,
                HttpOutcome::RateLimited(detail) | HttpOutcome::Error(detail) => {
                    if !all_primary_bars.is_empty() {
                        // Return partial history collected so far instead of failing the whole backtest.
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
            if let Some(ts) = page_earliest {
                earliest_primary_ts = Some(match earliest_primary_ts {
                    Some(prev) => prev.min(ts),
                    None => ts,
                });
            }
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

        // Best-effort DefiLlama pre-pool backfill when GeckoTerminal metadata exposes a CoinGecko ID.
        let mut backfill_bars: Vec<DailyBar> = Vec::new();
        if let Some(cg_id) = token_meta.coingecko_coin_id.as_deref() {
            let mut end_ts = earliest_primary_ts.unwrap_or(now_unix_secs);
            for _ in 0..MAX_DEFILLAMA_PAGES {
                let Some(spec) = build_defillama_backfill_spec(cg_id, end_ts) else {
                    break;
                };
                let Ok(HttpOutcome::Ok(body)) = fetch_json_bounded("DefiLlama", symbol, spec).await
                else {
                    break;
                };
                let Ok(page) = parse_defillama_chart(symbol, cg_id, &body) else {
                    break;
                };
                let count = page.bars.len();
                backfill_bars.extend(page.bars);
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
        }

        let merged = merge_onchain_bars(all_primary_bars, backfill_bars);
        Ok(build_onchain_price_series(&asset, &token_meta, merged)?)
    }
}

/// Composite [`PriceApi`] that routes canonical `{network}:{address}` on-chain symbols to
/// `onchain` and traditional Yahoo symbols (stocks, ETFs, `BTC-USD`, `^IRX`) to `yahoo`.
pub struct CompositePriceApi<Y, O> {
    pub yahoo: Y,
    pub onchain: O,
}

impl<Y: PriceApi, O: PriceApi> PriceApi for CompositePriceApi<Y, O> {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        if parse_canonical_onchain(symbol).is_some() {
            self.onchain.fetch_full_history(symbol, now_unix_secs).await
        } else {
            self.yahoo.fetch_full_history(symbol, now_unix_secs).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::block_on;
    use backtester_core::onchain::{OnChainNetwork, PoolTokenSide};
    use std::cell::RefCell;

    struct RecordingApi {
        calls: RefCell<Vec<String>>,
    }

    impl RecordingApi {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PriceApi for RecordingApi {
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
    fn geckoterminal_and_defillama_request_specs_use_manual_redirects_and_mapped_network_ids() {
        let polygon_asset = OnChainAsset {
            network: OnChainNetwork::Polygon,
            address: "0x2791bca1f2de4661ed88a30c99a7a9449aa84174".to_string(),
        };
        let pools_spec = build_token_pools_spec(&polygon_asset);
        assert_eq!(<&str>::from(pools_spec.redirect), "manual");
        assert_eq!(
            pools_spec.url,
            "https://api.geckoterminal.com/api/v2/networks/polygon_pos/tokens/0x2791bca1f2de4661ed88a30c99a7a9449aa84174/pools?page=1"
        );

        let rh_asset = OnChainAsset {
            network: OnChainNetwork::Robinhood,
            address: "0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca".to_string(),
        };
        let ohlcv_spec = build_ohlcv_spec(
            &rh_asset,
            &GeckoPoolTarget {
                pool_address: rh_asset.address.clone(),
                token_side: PoolTokenSide::Base,
            },
            Some(1_781_308_800),
        );
        assert_eq!(<&str>::from(ohlcv_spec.redirect), "manual");
        assert_eq!(
            ohlcv_spec.url,
            "https://api.geckoterminal.com/api/v2/networks/robinhood/pools/0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca/ohlcv/day?aggregate=1&limit=1000&currency=usd&token=base&before_timestamp=1781308800"
        );

        let llama = build_defillama_backfill_spec("blocktronics", 1_781_308_800)
            .expect("valid coingecko id");
        assert_eq!(<&str>::from(llama.redirect), "manual");
        assert_eq!(
            llama.url,
            "https://coins.llama.fi/chart/coingecko:blocktronics?end=1781308800&span=500&period=1d"
        );
        assert!(build_defillama_backfill_spec("../evil", 1_781_308_800).is_none());
    }

    #[test]
    fn composite_price_api_routes_onchain_symbols_separately_from_yahoo_tickers() {
        let composite = CompositePriceApi {
            yahoo: RecordingApi::new(),
            onchain: RecordingApi::new(),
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
        });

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
}
