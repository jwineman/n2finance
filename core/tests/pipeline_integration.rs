mod common;

use backtester_core::error::MarketDataError;
use backtester_core::market_data::{DataStore, MarketData, PriceApi};
use backtester_core::models::{PriceSeries, RiskFreeRate, TickerMetadata};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::Strategy;
use common::{bars_from_prices, run_bt, ticker_slice, trading_dates};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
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

struct InMemoryStore {
    series: RefCell<HashMap<String, PriceSeries>>,
    missing: RefCell<HashSet<String>>,
}

impl InMemoryStore {
    fn new(seed: HashMap<String, PriceSeries>) -> Self {
        Self {
            series: RefCell::new(seed),
            missing: RefCell::new(HashSet::new()),
        }
    }
}

impl DataStore for InMemoryStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        Ok(self.series.borrow().get(symbol).cloned())
    }

    async fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> Result<TickerMetadata, MarketDataError> {
        let mut stored = series.clone();
        stored.metadata.last_synced_at = synced_at;
        let meta = stored.metadata.clone();
        self.series
            .borrow_mut()
            .insert(stored.metadata.symbol.clone(), stored);
        Ok(meta)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        Ok(self.missing.borrow().contains(symbol))
    }

    async fn mark_missing(&self, symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
        self.missing.borrow_mut().insert(symbol.to_string());
        Ok(())
    }
}

struct StubPriceApi {
    responses: HashMap<String, PriceSeries>,
    calls: RefCell<Vec<String>>,
}

impl PriceApi for StubPriceApi {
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
fn stitched_pre_inception_index_and_live_etf_flows_end_to_end_through_market_data_and_run_backtest()
{
    // Pre-inception store-only index `IDX-MARNX` covers days 0..60 (2021),
    // live ETF `CLSE` fetched from PriceApi covers days 50..120 (2022+).
    // MarketData::load must stitch IDX-MARNX prior to CLSE's inception without ever calling
    // PriceApi for IDX-MARNX, cache CLSE in DataStore, and produce a continuous 120-day backtest!
    let all_dates = trading_dates("2021-10-01", 120);
    let idx_dates = &all_dates[..60];
    let live_dates = &all_dates[50..];

    let idx_prices: Vec<f64> = (0..idx_dates.len())
        .map(|i| 100.0 * 1.001_f64.powi(i as i32))
        .collect();
    // Live CLSE starts at $25 on day 50 and grows smoothly; stitching rescales IDX-MARNX seamlessly
    let live_prices: Vec<f64> = (0..live_dates.len())
        .map(|i| 25.0 * 1.001_f64.powi(i as i32))
        .collect();
    let spy_prices: Vec<f64> = (0..all_dates.len())
        .map(|i| 250.0 * 1.0005_f64.powi(i as i32))
        .collect();

    let now_unix = 1_700_000_000_i64;
    let mut seed_store = HashMap::new();
    seed_store.insert(
        "IDX-MARNX".to_string(),
        PriceSeries::new(
            "IDX-MARNX",
            Some("MARNX Predecessor NAV".to_string()),
            Some("USD".to_string()),
            bars_from_prices(idx_dates, &idx_prices),
            now_unix,
        ),
    );
    let store = InMemoryStore::new(seed_store);

    let mut api_responses = HashMap::new();
    api_responses.insert(
        "CLSE".to_string(),
        PriceSeries::new(
            "CLSE",
            Some("Convergence Long/Short Equity ETF".to_string()),
            Some("USD".to_string()),
            bars_from_prices(live_dates, &live_prices),
            now_unix,
        ),
    );
    api_responses.insert(
        "SPY".to_string(),
        PriceSeries::new(
            "SPY",
            Some("SPDR S&P 500".to_string()),
            Some("USD".to_string()),
            bars_from_prices(&all_dates, &spy_prices),
            now_unix,
        ),
    );
    let api = StubPriceApi {
        responses: api_responses,
        calls: RefCell::new(Vec::new()),
    };

    let md = block_on(MarketData::load(
        &["CLSE".to_string(), "SPY".to_string()],
        &api,
        &store,
        now_unix,
    ))
    .expect("MarketData::load should stitch IDX-MARNX + CLSE");

    // PriceApi was never called for store-only IDX-MARNX
    assert!(
        !api.calls.borrow().iter().any(|s| s == "IDX-MARNX"),
        "store-only index must never hit upstream PriceApi"
    );
    // CLSE series now spans the full stitched 120-day range
    let clse_bars = md.bars("CLSE").expect("stitched CLSE bars");
    assert_eq!(clse_bars.len(), all_dates.len());
    assert_eq!(clse_bars.first().expect("first").date, all_dates[0]);
    assert_eq!(
        clse_bars.last().expect("last").date,
        *all_dates.last().unwrap()
    );

    // Run full backtest on stitched CLSE + SPY
    let portfolio = Portfolio {
        name: "Long/Short Blend".to_string(),
        slices: vec![ticker_slice("CLSE", 50.0), ticker_slice("SPY", 50.0)],
        strategies: vec![Strategy::DriftBandRebalance {
            name: "Drift Band ±3%".to_string(),
            threshold_pct: 3.0,
        }],
    };
    let resp = run_bt(
        portfolio,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 3.0 },
    );
    assert_eq!(resp.start_date, all_dates[0]);
    assert_eq!(resp.end_date, *all_dates.last().unwrap());
    assert_eq!(resp.trading_days, all_dates.len());
    assert!(resp.portfolio.metrics.final_value > 10_000.0);

    // Second MarketData::load hits DataStore cache with zero additional PriceApi calls
    let calls_before = api.calls.borrow().len();
    let _md_cached = block_on(MarketData::load(
        &["CLSE".to_string(), "SPY".to_string()],
        &api,
        &store,
        now_unix,
    ))
    .expect("cached reload must succeed");
    assert_eq!(api.calls.borrow().len(), calls_before);
}
