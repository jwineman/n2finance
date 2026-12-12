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
#[cfg(target_arch = "wasm32")]
use worker::console_log;
use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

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

trait OnChainHttp {
    fn get_json(
        &self,
        provider: &str,
        symbol: &str,
        spec: UpstreamRequestSpec,
    ) -> impl Future<Output = Result<HttpOutcome, MarketDataError>>;
}

struct WorkerOnChainHttp;

impl OnChainHttp for WorkerOnChainHttp {
    async fn get_json(
        &self,
        provider: &str,
        symbol: &str,
        spec: UpstreamRequestSpec,
    ) -> Result<HttpOutcome, MarketDataError> {
        fetch_json_bounded(provider, symbol, spec).await
    }
}

async fn resolve_geckoterminal_pool<H: OnChainHttp>(
    http: &H,
    symbol: &str,
    asset: &OnChainAsset,
) -> Result<GeckoPoolTarget, MarketDataError> {
    // 1. Try token -> pools lookup (handles standard token contract addresses)
    match http
        .get_json("GeckoTerminal", symbol, build_token_pools_spec(asset))
        .await?
    {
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
    match http
        .get_json("GeckoTerminal", symbol, build_single_pool_spec(asset))
        .await?
    {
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

struct GeckoTerminalClient<H> {
    http: H,
}

impl<H: OnChainHttp> PriceApi for GeckoTerminalClient<H> {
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

        #[cfg(target_arch = "wasm32")]
        console_log!(
            "{}",
            serde_json::json!({
                "event": "onchain_cache_miss_fetch",
                "symbol": symbol,
                "network": asset.network.canonical_slug(),
            })
        );

        let target = resolve_geckoterminal_pool(&self.http, symbol, &asset).await?;
        let mut all_primary_bars: Vec<DailyBar> = Vec::new();
        let mut token_meta = GeckoTokenMeta::default();
        let mut before_ts: Option<i64> = None;
        let mut earliest_primary_ts: Option<i64> = None;

        for page_idx in 0..MAX_OHLCV_PAGES {
            let spec = build_ohlcv_spec(&asset, &target, before_ts);
            let body = match self.http.get_json("GeckoTerminal", symbol, spec).await? {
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
                let Ok(HttpOutcome::Ok(body)) = self.http.get_json("DefiLlama", symbol, spec).await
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
        // Incremental on-chain tail refresh: fetch only the most recent OHLCV page (skipping
        // multi-page pagination and DefiLlama backfill) so EOD updates cost 2 HTTP subrequests
        // instead of 11.
        let target = resolve_geckoterminal_pool(&self.http, symbol, &asset).await?;
        let spec = build_ohlcv_spec(&asset, &target, None);
        let body = match self.http.get_json("GeckoTerminal", symbol, spec).await? {
            HttpOutcome::Ok(body) => body,
            HttpOutcome::NotFound => {
                return Err(MarketDataError::NotFound {
                    symbol: symbol.to_string(),
                });
            }
            HttpOutcome::RateLimited(detail) | HttpOutcome::Error(detail) => {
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

/// Upstream [`PriceApi`] client fetching daily USD history for `{network}:{address}` on-chain
/// tokens via GeckoTerminal v2 (with best-effort DefiLlama pre-pool backfill).
pub struct GeckoTerminalApi;

impl PriceApi for GeckoTerminalApi {
    async fn fetch_full_history(
        &self,
        symbol: &str,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let client = GeckoTerminalClient {
            http: WorkerOnChainHttp,
        };
        client.fetch_full_history(symbol, now_unix_secs).await
    }

    async fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        let client = GeckoTerminalClient {
            http: WorkerOnChainHttp,
        };
        client
            .fetch_range(symbol, period1_unix_secs, now_unix_secs)
            .await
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

    async fn fetch_range(
        &self,
        symbol: &str,
        period1_unix_secs: i64,
        now_unix_secs: i64,
    ) -> Result<PriceSeries, MarketDataError> {
        if parse_canonical_onchain(symbol).is_some() {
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

    struct StubOnChainHttp<'a> {
        responses: std::collections::HashMap<String, String>,
        log: &'a SharedEventLog,
        provider_calls: RefCell<Vec<(String, String)>>,
    }

    impl<'a> StubOnChainHttp<'a> {
        fn new(log: &'a SharedEventLog, entries: &[(&str, &str)]) -> Self {
            Self {
                responses: entries
                    .iter()
                    .map(|(url, body)| ((*url).to_string(), (*body).to_string()))
                    .collect(),
                log,
                provider_calls: RefCell::new(Vec::new()),
            }
        }

        fn count_for(&self, provider: &str) -> usize {
            self.provider_calls
                .borrow()
                .iter()
                .filter(|(p, _)| p == provider)
                .count()
        }
    }

    impl OnChainHttp for &StubOnChainHttp<'_> {
        async fn get_json(
            &self,
            provider: &str,
            _symbol: &str,
            spec: UpstreamRequestSpec,
        ) -> Result<HttpOutcome, MarketDataError> {
            self.log.push(format!("http:{provider}:{}", spec.url));
            self.provider_calls
                .borrow_mut()
                .push((provider.to_string(), spec.url.clone()));
            match self.responses.get(&spec.url) {
                Some(body) => Ok(HttpOutcome::Ok(body.clone())),
                None => Ok(HttpOutcome::NotFound),
            }
        }
    }

    struct RecordingKvStore<'a> {
        series: RefCell<std::collections::HashMap<String, PriceSeries>>,
        missing: RefCell<std::collections::HashSet<String>>,
        log: &'a SharedEventLog,
    }

    impl<'a> RecordingKvStore<'a> {
        fn new(log: &'a SharedEventLog) -> Self {
            Self {
                series: RefCell::new(std::collections::HashMap::new()),
                missing: RefCell::new(std::collections::HashSet::new()),
                log,
            }
        }
    }

    impl backtester_core::market_data::DataStore for RecordingKvStore<'_> {
        async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
            self.log.push(format!("kv:get:{symbol}"));
            Ok(self.series.borrow().get(symbol).cloned())
        }

        async fn save_ticker(
            &self,
            series: &PriceSeries,
            synced_at: i64,
        ) -> Result<backtester_core::models::TickerMetadata, MarketDataError> {
            let symbol = &series.metadata.symbol;
            self.log.push(format!("kv:put:{symbol}"));
            let meta = backtester_core::models::TickerMetadata::from_bars(
                symbol,
                series.metadata.name.clone(),
                series.metadata.currency.clone(),
                &series.bars,
                synced_at,
            );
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
            self.log.push(format!("kv:is_missing:{symbol}"));
            Ok(self.missing.borrow().contains(symbol))
        }

        async fn mark_missing(&self, symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
            self.log.push(format!("kv:mark_missing:{symbol}"));
            self.missing.borrow_mut().insert(symbol.to_string());
            Ok(())
        }
    }

    #[test]
    fn onchain_load_checks_kv_first_fetches_geckoterminal_and_defillama_on_miss_and_serves_kv_on_repeat()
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
        // Earliest GeckoTerminal candle below is 2026-10-12 (1791763200) -> DefiLlama backfill uses end=1791763200&span=500
        let llama_url =
            "https://coins.llama.fi/chart/coingecko:derive?end=1791763200&span=500&period=1d";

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
        // DefiLlama returns an older 2025-01-15 bar (1736899200) + overlapping 2026-10-12 bar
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
        let stub_http = StubOnChainHttp::new(
            &log,
            &[
                (&pools_url, &pools_json),
                (&ohlcv_url, &ohlcv_json),
                (llama_url, llama_json),
            ],
        );
        let kv = RecordingKvStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingApi::new(),
            onchain: GeckoTerminalClient { http: &stub_http },
        };

        let tickers = vec![drv_symbol.clone()];

        // 1. First load: KV miss -> calls GeckoTerminal + DefiLlama -> merges & persists into KV
        let first = block_on(MarketData::load(&tickers, &api, &kv, 1_797_000_000))
            .expect("first on-chain load should succeed");

        let first_events = log.snapshot();
        assert_eq!(
            first_events[0],
            format!("kv:get:{drv_symbol}"),
            "KV must be queried before any upstream API call"
        );
        assert_eq!(
            first_events[1],
            format!("kv:is_missing:{drv_symbol}"),
            "KV negative cache must be checked before hitting upstream"
        );
        assert_eq!(stub_http.count_for("GeckoTerminal"), 2);
        assert_eq!(stub_http.count_for("DefiLlama"), 1);
        assert!(api.yahoo.calls.borrow().is_empty());
        assert_eq!(
            first_events.last().map(String::as_str),
            Some(format!("kv:put:{drv_symbol}").as_str()),
            "merged series must be persisted to KV"
        );

        let cov = first
            .coverage_by_ticker
            .get(&drv_symbol)
            .expect("coverage entry");
        assert_eq!(cov.origin, DataOrigin::Upstream);
        assert_eq!(cov.name.as_deref(), Some("DRV (Base)"));
        assert_eq!(cov.first_date, "2025-01-15");
        assert_eq!(cov.last_date, "2026-10-13");
        assert_eq!(cov.total_rows, 3);
        let bars = first.bars_by_ticker.get(&drv_symbol).expect("bars");
        assert!((bars[0].close - 0.25).abs() < 1e-12);
        // Overlapping 2026-10-12 keeps GeckoTerminal's 0.50 rather than DefiLlama's 0.99
        assert!((bars[1].close - 0.50).abs() < 1e-12);

        // 2. Second load: served strictly from KV with ZERO GeckoTerminal or DefiLlama calls
        let second = block_on(MarketData::load(&tickers, &api, &kv, 1_797_000_060))
            .expect("second on-chain load should hit KV");

        assert_eq!(
            second.coverage_by_ticker.get(&drv_symbol).unwrap().origin,
            DataOrigin::Cache
        );
        assert_eq!(second.bars_by_ticker.get(&drv_symbol).unwrap().len(), 3);
        assert_eq!(
            stub_http.count_for("GeckoTerminal"),
            2,
            "repeat request must not call GeckoTerminal again"
        );
        assert_eq!(
            stub_http.count_for("DefiLlama"),
            1,
            "repeat request must not call DefiLlama again"
        );
        assert!(api.yahoo.calls.borrow().is_empty());
    }

    #[test]
    fn onchain_pasted_pool_address_falls_back_to_single_pool_lookup_and_caches_in_kv() {
        use backtester_core::market_data::MarketData;
        use backtester_core::models::DataOrigin;

        let pool_addr = "0x135bb6b7f4480cc698b0483182e780253db19f87";
        let symbol = format!("base:{pool_addr}");

        // `/tokens/{pool_addr}/pools` is intentionally absent (-> 404 NotFound) so client falls back to `/pools/{pool_addr}`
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
        let stub_http = StubOnChainHttp::new(
            &log,
            &[
                (&single_pool_url, &single_pool_json),
                (&ohlcv_url, ohlcv_json),
            ],
        );
        let kv = RecordingKvStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingApi::new(),
            onchain: GeckoTerminalClient { http: &stub_http },
        };

        let tickers = vec![symbol.clone()];
        let first = block_on(MarketData::load(&tickers, &api, &kv, 1_797_033_600))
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
        // 3 GeckoTerminal calls: /tokens/.../pools (404) -> /pools/{addr} (200) -> /ohlcv/day (200)
        assert_eq!(stub_http.count_for("GeckoTerminal"), 3);
        assert_eq!(stub_http.count_for("DefiLlama"), 0);

        let second = block_on(MarketData::load(&tickers, &api, &kv, 1_797_033_660))
            .expect("second load must hit KV");
        assert_eq!(
            second.coverage_by_ticker.get(&symbol).unwrap().origin,
            DataOrigin::Cache
        );
        assert_eq!(stub_http.count_for("GeckoTerminal"), 3);
    }

    #[test]
    fn onchain_404_negatively_caches_in_kv_so_repeat_lookup_skips_geckoterminal() {
        use backtester_core::market_data::MarketData;

        let missing_symbol = "base:0xdeaddeaddeaddeaddeaddeaddeaddeaddeaddead".to_string();
        let log = SharedEventLog::new();
        let stub_http = StubOnChainHttp::new(&log, &[]);
        let kv = RecordingKvStore::new(&log);
        let api = CompositePriceApi {
            yahoo: RecordingApi::new(),
            onchain: GeckoTerminalClient { http: &stub_http },
        };

        let tickers = vec![missing_symbol.clone()];
        let first_err = block_on(MarketData::load(&tickers, &api, &kv, 1_797_000_000))
            .expect_err("unknown on-chain address must return NotFound");
        assert!(matches!(first_err, MarketDataError::NotFound { .. }));
        // Tried /tokens/.../pools + /pools/... (2 calls), then wrote kv:mark_missing
        assert_eq!(stub_http.count_for("GeckoTerminal"), 2);
        assert!(
            log.snapshot()
                .contains(&format!("kv:mark_missing:{missing_symbol}"))
        );

        let second_err = block_on(MarketData::load(&tickers, &api, &kv, 1_797_000_060))
            .expect_err("repeat lookup must still return NotFound from negative cache");
        assert!(matches!(second_err, MarketDataError::NotFound { .. }));
        assert_eq!(
            stub_http.count_for("GeckoTerminal"),
            2,
            "negative cache in KV must prevent repeat GeckoTerminal calls"
        );
    }
}
