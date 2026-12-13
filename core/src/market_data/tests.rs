use super::*;
use crate::backtest::{RiskFreeSchedule, run_portfolio_backtest, validate_portfolio_request};
use crate::models::{AllocationInput, BacktestRequest, RiskFreeRate};
use crate::test_support::{block_on, make_bars};
use std::cell::RefCell;
use std::collections::HashSet;

struct InMemoryDataStore {
    entries: RefCell<HashMap<String, PriceSeries>>,
    missing: RefCell<HashSet<String>>,
}

impl InMemoryDataStore {
    fn empty() -> Self {
        Self {
            entries: RefCell::new(HashMap::new()),
            missing: RefCell::new(HashSet::new()),
        }
    }

    fn insert(&self, symbol: &str, bars: Vec<DailyBar>, synced_at: i64) {
        let series = PriceSeries::new(
            symbol,
            Some(format!("{symbol} ETF")),
            Some("USD".to_string()),
            bars,
            synced_at,
        );
        self.entries.borrow_mut().insert(symbol.to_string(), series);
    }

    fn with_entry(symbol: &str, bars: Vec<DailyBar>, synced_at: i64) -> Self {
        let store = Self::empty();
        store.insert(symbol, bars, synced_at);
        store
    }

    fn contains(&self, symbol: &str) -> bool {
        self.entries.borrow().contains_key(symbol)
    }
}

impl DataStore for InMemoryDataStore {
    async fn ticker(&self, symbol: &str) -> Result<Option<PriceSeries>, MarketDataError> {
        Ok(self.entries.borrow().get(symbol).cloned())
    }

    async fn save_ticker(
        &self,
        series: &PriceSeries,
        synced_at: i64,
    ) -> Result<TickerMetadata, MarketDataError> {
        let metadata = TickerMetadata::from_bars(
            series.metadata.symbol.clone(),
            series.metadata.name.clone(),
            series.metadata.currency.clone(),
            &series.bars,
            synced_at,
        )
        .with_coingecko_id(series.metadata.coingecko_id.clone());
        self.entries.borrow_mut().insert(
            metadata.symbol.clone(),
            PriceSeries {
                bars: series.bars.clone(),
                metadata: metadata.clone(),
                dividends: series.dividends.clone(),
                splits: series.splits.clone(),
            },
        );
        Ok(metadata)
    }

    async fn is_missing(&self, symbol: &str) -> Result<bool, MarketDataError> {
        Ok(self.missing.borrow().contains(symbol))
    }

    async fn mark_missing(&self, symbol: &str, _synced_at: i64) -> Result<(), MarketDataError> {
        self.missing.borrow_mut().insert(symbol.to_string());
        Ok(())
    }
}

struct FakePriceApi {
    responses: HashMap<String, PriceSeries>,
    calls: RefCell<Vec<String>>,
}

impl FakePriceApi {
    fn with_series(items: &[(&str, &[(&str, f64)])]) -> Self {
        let mut responses = HashMap::new();
        for &(symbol, pairs) in items {
            responses.insert(
                symbol.to_string(),
                PriceSeries::new(
                    symbol,
                    Some(format!("{symbol} Spot/ETF")),
                    Some("USD".to_string()),
                    make_bars(pairs),
                    0,
                ),
            );
        }
        Self {
            responses,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl PriceApi for FakePriceApi {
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
fn serves_cached_ticker_without_calling_price_api_under_cache_only_policy() {
    let store = InMemoryDataStore::with_entry(
        "SPY",
        make_bars(&[("2020-01-02", 320.0), ("2020-01-03", 325.0)]),
        1_600_000_000,
    );
    let api = FakePriceApi::with_series(&[]);

    // CacheOnly policy never hits upstream even years later (offline CLI / replay mode).
    let md = block_on(MarketData::load_with_policy(
        &["spy".to_string()],
        &api,
        &store,
        1_900_000_000,
        FreshnessPolicy::CacheOnly,
    ))
    .unwrap();

    assert_eq!(md.coverage("spy").unwrap().origin, DataOrigin::Cache);
    assert_eq!(md.bars("spy").unwrap().len(), 2);
    assert!(api.calls().is_empty());
}

#[test]
fn fetches_once_on_cache_miss_persists_and_hits_store_within_cooldown() {
    let api =
        FakePriceApi::with_series(&[("VTI", &[("2024-01-02", 240.0), ("2024-01-03", 242.0)])]);
    let store = InMemoryDataStore::empty();

    // 2024-01-04 12:00 UTC (before US market close -> 2024-01-03 is latest completed session)
    let first_ts = 1_704_369_600;
    let first = block_on(MarketData::load(
        &["vti".to_string()],
        &api,
        &store,
        first_ts,
    ))
    .unwrap();
    assert_eq!(first.coverage("vti").unwrap().origin, DataOrigin::Upstream);
    assert_eq!(first.bars("vti").unwrap().len(), 2);
    assert!(store.contains("VTI"));
    assert_eq!(api.calls(), vec!["VTI"]);

    let second = block_on(MarketData::load(
        &["VTI".to_string()],
        &api,
        &store,
        first_ts + 3_600,
    ))
    .unwrap();
    assert_eq!(second.coverage("VTI").unwrap().origin, DataOrigin::Cache);
    assert_eq!(second.bars("VTI").unwrap().len(), 2);
    assert_eq!(api.calls(), vec!["VTI"]);
}

#[test]
fn tail_refresh_appends_new_bars_and_chains_adj_close_across_ex_dividend_without_full_refetch() {
    struct TailStubApi {
        tail_resp: PriceSeries,
        full_calls: RefCell<usize>,
        range_calls: RefCell<Vec<(String, i64)>>,
    }

    impl PriceApi for TailStubApi {
        async fn fetch_full_history(
            &self,
            _symbol: &str,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            *self.full_calls.borrow_mut() += 1;
            Err(MarketDataError::Upstream {
                symbol: "VTI".to_string(),
                detail: "unexpected full refetch".to_string(),
            })
        }

        async fn fetch_range(
            &self,
            symbol: &str,
            period1_unix_secs: i64,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            self.range_calls
                .borrow_mut()
                .push((symbol.to_string(), period1_unix_secs));
            Ok(self.tail_resp.clone())
        }
    }

    // Cached through Fri 2024-01-05 (close = 100, adj_close = 100)
    let store = InMemoryDataStore::with_entry(
        "VTI",
        vec![
            DailyBar {
                date: "2024-01-04".to_string(),
                close: 99.0,
                adj_close: 99.0,
            },
            DailyBar {
                date: "2024-01-05".to_string(),
                close: 100.0,
                adj_close: 100.0,
            },
        ],
        1_704_499_200, // 2024-01-06 00:00 UTC
    );

    // On Mon 2024-01-08, VTI goes ex-dividend $2.00 and closes flat ex-div at 98.0.
    // Yahoo backward-adjusts Fri adj_close to 98.0 while leaving Fri close = 100.0.
    let tail = PriceSeries::new(
        "VTI",
        Some("Vanguard Total Stock Market ETF".to_string()),
        Some("USD".to_string()),
        vec![
            DailyBar {
                date: "2024-01-05".to_string(),
                close: 100.0,
                adj_close: 98.0,
            },
            DailyBar {
                date: "2024-01-08".to_string(),
                close: 98.0,
                adj_close: 98.0,
            },
        ],
        0,
    );
    let api = TailStubApi {
        tail_resp: tail,
        full_calls: RefCell::new(0),
        range_calls: RefCell::new(Vec::new()),
    };

    // Tue 2024-01-09 15:00 UTC -> expects 2024-01-08
    let now_ts = 1_704_812_400;
    let md = block_on(MarketData::load(&["VTI".to_string()], &api, &store, now_ts)).unwrap();
    assert_eq!(*api.full_calls.borrow(), 0);
    assert_eq!(api.range_calls.borrow().len(), 1);

    let bars = md.bars("VTI").unwrap();
    assert_eq!(bars.len(), 3);
    // Historical Fri bar is untouched (append-only)
    assert!((bars[1].adj_close - 100.0).abs() < 1e-9);
    // Chained Mon bar preserves exact 0% total return (100 -> 100) and exact 2% dividend yield
    assert!((bars[2].close - 98.0).abs() < 1e-9);
    assert!((bars[2].adj_close - 100.0).abs() < 1e-9);
    let div_yields = crate::backtest::extract_daily_dividend_yields(bars);
    assert!((div_yields["2024-01-08"] - 0.02).abs() < 1e-9);
}

#[test]
fn tail_refresh_detects_split_on_overlap_and_falls_back_to_full_refetch() {
    struct SplitStubApi {
        tail_resp: PriceSeries,
        full_resp: PriceSeries,
        full_calls: RefCell<usize>,
    }

    impl PriceApi for SplitStubApi {
        async fn fetch_full_history(
            &self,
            _symbol: &str,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            *self.full_calls.borrow_mut() += 1;
            Ok(self.full_resp.clone())
        }

        async fn fetch_range(
            &self,
            _symbol: &str,
            _period1_unix_secs: i64,
            _now_unix_secs: i64,
        ) -> Result<PriceSeries, MarketDataError> {
            Ok(self.tail_resp.clone())
        }
    }

    let store = InMemoryDataStore::with_entry(
        "NVDA",
        make_bars(&[("2024-06-06", 1200.0), ("2024-06-07", 1208.0)]),
        1_717_804_800,
    );
    // After 10:1 split on 2024-06-10, Yahoo reports split-adjusted 2024-06-07 close = 120.8
    let tail = PriceSeries::new(
        "NVDA",
        None,
        Some("USD".to_string()),
        make_bars(&[("2024-06-07", 120.8), ("2024-06-10", 121.8)]),
        0,
    );
    let full = PriceSeries::new(
        "NVDA",
        None,
        Some("USD".to_string()),
        make_bars(&[
            ("2024-06-06", 120.0),
            ("2024-06-07", 120.8),
            ("2024-06-10", 121.8),
        ]),
        0,
    );
    let api = SplitStubApi {
        tail_resp: tail,
        full_resp: full,
        full_calls: RefCell::new(0),
    };

    let md = block_on(MarketData::load(
        &["NVDA".to_string()],
        &api,
        &store,
        1_718_121_600, // 2024-06-11 16:00 UTC
    ))
    .unwrap();

    assert_eq!(*api.full_calls.borrow(), 1);
    let bars = md.bars("NVDA").unwrap();
    assert_eq!(bars.len(), 3);
    assert!((bars[0].close - 120.0).abs() < 1e-9);
    assert!((bars[2].close - 121.8).abs() < 1e-9);
}

#[test]
fn tail_refresh_degrades_gracefully_on_upstream_error_and_enforces_onchain_budget() {
    let store = InMemoryDataStore::with_entry(
        "SPY",
        make_bars(&[("2024-01-02", 470.0), ("2024-01-03", 472.0)]),
        1_704_326_400,
    );
    // Empty FakePriceApi returns NotFound when tail refresh fires -> must still serve cached SPY!
    let api = FakePriceApi::with_series(&[]);
    let md = block_on(MarketData::load(
        &["SPY".to_string()],
        &api,
        &store,
        1_710_000_000,
    ))
    .unwrap();
    assert_eq!(md.coverage("SPY").unwrap().origin, DataOrigin::Cache);
    assert_eq!(md.bars("SPY").unwrap().len(), 2);

    // Requesting 4 uncached on-chain tokens in one invocation trips MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST (3)
    let empty_store = InMemoryDataStore::empty();
    let budget_api = FakePriceApi::with_series(&[]);
    let tickers = vec![
        "base:0x1111111111111111111111111111111111111111".to_string(),
        "base:0x2222222222222222222222222222222222222222".to_string(),
        "base:0x3333333333333333333333333333333333333333".to_string(),
        "base:0x4444444444444444444444444444444444444444".to_string(),
    ];
    let err = block_on(MarketData::load(
        &tickers,
        &budget_api,
        &empty_store,
        1_710_000_000,
    ))
    .unwrap_err();
    assert!(matches!(
        err,
        MarketDataError::FetchBudgetExceeded {
            requested: 4,
            limit: MAX_UNCACHED_ONCHAIN_FETCHES_PER_REQUEST
        }
    ));
    assert!(budget_api.calls().is_empty());
}

#[test]
fn propagates_not_found_without_writing_to_store() {
    let api = FakePriceApi::with_series(&[]);
    let store = InMemoryDataStore::empty();

    let err = block_on(MarketData::load(
        &["NOPE".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .unwrap_err();
    assert!(matches!(err, MarketDataError::NotFound { ref symbol } if symbol == "NOPE"));
    assert!(!store.contains("NOPE"));
}

#[test]
fn rejects_single_bar_upstream_series_without_persisting_to_store() {
    let api = FakePriceApi::with_series(&[("NEWIPO", &[("2026-12-07", 50.0)])]);
    let store = InMemoryDataStore::empty();

    let err = block_on(MarketData::load(
        &["NEWIPO".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .unwrap_err();
    assert!(matches!(
        err,
        MarketDataError::Parse(crate::error::ParseError::NoValidPrices { ref symbol })
            if symbol == "NEWIPO"
    ));
    assert!(!store.contains("NEWIPO"));
}

fn assert_market_data_proxies_etf_through_backtest(
    etf_ticker: &str,
    expected_proxy: &str,
    expected_expense_ratio_pct: f64,
    proxy_bars: &[(&str, f64)],
) {
    let api = FakePriceApi::with_series(&[(expected_proxy, proxy_bars)]);
    let store = InMemoryDataStore::empty();

    let req = BacktestRequest {
        portfolio: crate::portfolio::Portfolio::from_flat(
            etf_ticker,
            &[AllocationInput {
                ticker: etf_ticker.into(),
                weight: 100.0,
            }],
            None,
        ),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).unwrap();
    let logical = spec.leaf_tickers();

    let market_data = block_on(MarketData::load(&logical, &api, &store, 1_700_000_000)).unwrap();
    assert_eq!(api.calls(), vec![expected_proxy]);
    assert!(store.contains(expected_proxy));

    let res =
        run_portfolio_backtest(&req, spec, RiskFreeSchedule::Constant(0.0), &market_data).unwrap();

    assert_eq!(res.start_date, proxy_bars[0].0);
    assert_eq!(res.end_date, proxy_bars.last().unwrap().0);
    assert_eq!(res.ticker_coverage[0].ticker, etf_ticker);
    assert_eq!(
        res.ticker_coverage[0].proxy_ticker.as_deref(),
        Some(expected_proxy)
    );
    let expected_final = 10_000.0 * (proxy_bars.last().unwrap().1 / proxy_bars[0].1);
    assert!((res.portfolio.metrics.final_value - expected_final).abs() < 1e-6);
    assert!((res.portfolio.expense_ratio_pct.unwrap() - expected_expense_ratio_pct).abs() < 1e-6);
}

#[test]
fn market_data_loads_gld_history_when_portfolio_holds_gldm() {
    assert_market_data_proxies_etf_through_backtest(
        "GLDM",
        "GLD",
        0.10,
        &[
            ("2017-12-01", 120.0),
            ("2018-01-02", 126.0),
            ("2018-06-01", 132.0),
        ],
    );
}

#[test]
fn market_data_loads_btc_history_when_portfolio_holds_ibit() {
    assert_market_data_proxies_etf_through_backtest(
        "IBIT",
        "BTC-USD",
        0.25,
        &[
            ("2017-12-01", 10_000.0),
            ("2018-01-02", 15_000.0),
            ("2018-06-01", 12_000.0),
        ],
    );
}

#[test]
fn market_data_loads_eth_history_when_portfolio_holds_ethb() {
    assert_market_data_proxies_etf_through_backtest(
        "ETHB",
        "ETH-USD",
        0.25,
        &[
            ("2017-12-01", 450.0),
            ("2018-01-02", 900.0),
            ("2018-06-01", 675.0),
        ],
    );
}

#[test]
fn deduplicates_upstream_fetch_when_both_etf_and_proxy_are_requested() {
    let api =
        FakePriceApi::with_series(&[("GLD", &[("2020-01-02", 140.0), ("2020-01-03", 142.0)])]);
    let store = InMemoryDataStore::empty();

    let loaded = block_on(MarketData::load(
        &["GLDM".to_string(), "GLD".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .unwrap();

    assert_eq!(api.calls(), vec!["GLD"]);
    assert_eq!(loaded.bars_by_ticker["GLDM"].len(), 2);
    assert_eq!(loaded.bars_by_ticker["GLD"].len(), 2);
    assert_eq!(
        loaded.coverage_by_ticker["GLDM"].proxy_ticker.as_deref(),
        Some("GLD")
    );
    assert_eq!(loaded.coverage_by_ticker["GLD"].proxy_ticker, None);
}

#[test]
fn load_cached_reads_only_cached_entries_and_omits_misses() {
    let store = InMemoryDataStore::with_entry(
        "GLD",
        make_bars(&[("2020-01-02", 140.0), ("2020-01-03", 142.0)]),
        1_700_000_000,
    );

    let loaded = block_on(MarketData::load_cached(
        &["GLDM".to_string(), "UNCACHED".to_string()],
        &store,
    ))
    .unwrap();

    assert_eq!(loaded.bars_by_ticker.len(), 1);
    assert_eq!(loaded.bars_by_ticker["GLDM"].len(), 2);
    assert!(!loaded.bars_by_ticker.contains_key("UNCACHED"));
    assert!(!store.contains("UNCACHED"));
}

#[test]
fn stitches_pre_inception_index_from_store_preserving_dividend_ratio_and_fee_drag() {
    let live_dbmf = vec![
        DailyBar {
            date: "2019-05-08".into(),
            close: 25.0,
            adj_close: 20.0, // ratio = 0.80
        },
        DailyBar {
            date: "2020-05-08".into(),
            close: 25.0,
            adj_close: 21.0, // ratio steps to 0.84 (~4.76% real ETF distribution)
        },
    ];
    let idx_ussv = make_bars(&[
        ("2018-05-08", 100.0),
        ("2019-05-08", 110.0), // +10% gross over 1.00 years
        ("2020-05-08", 115.0), // post-inception index bar must be ignored
    ]);

    let store = InMemoryDataStore::with_entry("IDX-KF-USSV", idx_ussv, 1_700_000_000);
    store.insert("AVUV", live_dbmf.clone(), 1_700_000_000);

    let api = FakePriceApi::with_series(&[]);
    let loaded = block_on(MarketData::load(
        &["AVUV".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("stitched load");

    assert!(api.calls().is_empty());
    let bars = &loaded.bars_by_ticker["AVUV"];
    assert_eq!(bars.len(), 3);
    assert_eq!(bars[0].date, "2018-05-08");
    assert_eq!(bars[1].date, "2019-05-08");
    assert_eq!(bars[2].date, "2020-05-08");

    // Live bars are completely untouched.
    assert!((bars[1].adj_close - 20.0).abs() < 1e-12);
    assert!((bars[2].adj_close - 21.0).abs() < 1e-12);

    // Pre-inception return reflects +10% gross minus 25 bps/yr fee drag over 365 days.
    let dt_years = 365.0 / 365.25;
    let expected_net_factor = 1.10 * (1.0 - 0.0025_f64).powf(dt_years);
    let actual_net_factor = bars[1].adj_close / bars[0].adj_close;
    assert!(
        (actual_net_factor - expected_net_factor).abs() < 1e-6,
        "expected net factor {expected_net_factor:.6}, got {actual_net_factor:.6}"
    );

    // Dividend ratio continuity: stitched bar preserves 0.80 ratio so live ETF dividend is intact.
    assert!((bars[0].adj_close / bars[0].close - 0.80).abs() < 1e-9);
    let div_yields = crate::backtest::extract_daily_dividend_yields(bars.iter());
    assert_eq!(div_yields.len(), 1);
    assert!(div_yields.contains_key("2020-05-08"));

    assert_eq!(
        loaded.coverage_by_ticker["AVUV"].proxy_ticker.as_deref(),
        Some("Ken French US Small Value pre-2019-05-08")
    );
}

#[test]
fn falls_back_to_live_etf_without_hitting_api_when_backfill_index_is_missing_from_store() {
    let api = FakePriceApi::with_series(&[("CLSE", &[("2022-02-23", 25.0), ("2023-02-23", 27.0)])]);
    let store = InMemoryDataStore::empty();

    let loaded = block_on(MarketData::load(
        &["CLSE".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("live fallback");

    // Must never attempt to fetch store-only IDX-MARNX from Yahoo Finance.
    assert_eq!(api.calls(), vec!["CLSE"]);
    assert_eq!(loaded.bars_by_ticker["CLSE"].len(), 2);
    assert_eq!(loaded.coverage_by_ticker["CLSE"].proxy_ticker, None);
}

#[test]
fn price_source_resolves_direct_proxy_and_stitched_backfills_declaratively() {
    assert_eq!(PriceSource::resolve("VT"), PriceSource::live("VT"));
    assert_eq!(PriceSource::resolve("GLDM"), PriceSource::proxy("GLD"));
    assert_eq!(PriceSource::resolve("IBIT"), PriceSource::proxy("BTC-USD"));
    assert_eq!(PriceSource::resolve("ETHB"), PriceSource::proxy("ETH-USD"));

    assert_eq!(
        PriceSource::resolve("DBMF"),
        PriceSource::live("DBMF").backfill_portfolio_with_mode(
            dbmf_backfill_portfolio(),
            "CTA Mutual Fund Basket (1.35x)",
            -75.0,
            InceptionMode::AvailableSlices,
        )
    );
    assert_eq!(
        PriceSource::resolve("CLSE"),
        PriceSource::live("CLSE").backfill_index("IDX-MARNX", "MARNX", 0.0)
    );
    assert_eq!(
        PriceSource::resolve("AVUV"),
        PriceSource::live("AVUV").backfill_index("IDX-KF-USSV", "Ken French US Small Value", 25.0)
    );
    assert_eq!(
        PriceSource::resolve("AVDV"),
        PriceSource::live("AVDV").backfill_index(
            "IDX-KF-INTLSV",
            "Ken French Intl Small Value",
            36.0
        )
    );
    assert_eq!(
        PriceSource::resolve("SPMO"),
        PriceSource::live("SPMO").backfill_index("IDX-KF-USMOM", "Ken French US Momentum", 13.0)
    );
}

#[test]
fn price_source_before_cutoff_splices_index_strictly_prior_to_explicit_date() {
    let live = make_bars(&[
        ("2018-06-01", 90.0),
        ("2019-01-02", 100.0),
        ("2020-01-02", 120.0),
    ]);
    let index = make_bars(&[
        ("2017-01-03", 50.0),
        ("2018-06-01", 60.0),
        ("2019-01-02", 80.0),
    ]);

    let source = PriceSource::live("TEST")
        .backfill_index("IDX-TEST", "Test Index", 0.0)
        .before("2019-01-02");
    let backfills = HashMap::from([("index:IDX-TEST".to_string(), index)]);
    let primary = PriceSeries::new("TEST", Some("Test ETF".into()), Some("USD".into()), live, 0);

    let (bars, coverage) = source.materialize("TEST", primary, DataOrigin::Cache, &backfills, None);
    let dates: Vec<&str> = bars.iter().map(|b| b.date.as_str()).collect();
    assert_eq!(
        dates,
        vec!["2017-01-03", "2018-06-01", "2019-01-02", "2020-01-02"]
    );
    // Anchor is 2019-01-02 (index 80 -> live 100, scale 1.25): 2017-01-03 becomes 50 * 1.25 = 62.5.
    assert!((bars[0].adj_close - 62.5).abs() < 1e-9);
    assert!((bars[1].adj_close - 75.0).abs() < 1e-9);
    assert!((bars[2].adj_close - 100.0).abs() < 1e-9);
    assert_eq!(
        coverage.proxy_ticker.as_deref(),
        Some("Test Index pre-2019-01-02")
    );
}

#[test]
fn negatively_caches_not_found_so_repeated_lookups_skip_price_api() {
    let api = FakePriceApi::with_series(&[]);
    let store = InMemoryDataStore::empty();
    let tickers = vec!["NOPE".to_string()];

    let first = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_000));
    assert!(matches!(
        first,
        Err(MarketDataError::NotFound { ref symbol }) if symbol == "NOPE"
    ));
    assert_eq!(api.calls(), vec!["NOPE"]);

    // Replaying the same nonexistent ticker must hit the negative cache with zero PriceApi calls.
    let second = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_060));
    assert!(matches!(
        second,
        Err(MarketDataError::NotFound { ref symbol }) if symbol == "NOPE"
    ));
    assert_eq!(api.calls(), vec!["NOPE"]);
}

#[test]
fn load_fetches_cache_misses_in_bounded_chunks_and_stops_early_on_error() {
    let bars = &[("2024-01-02", 100.0), ("2024-01-03", 101.0)];
    // 8 tickers requested: BAD1 fails in the first chunk (chunk size 4), so tickers in
    // chunk 2 (AAA5..AAA8) must never be fetched from PriceApi or written to DataStore.
    let api = FakePriceApi::with_series(&[
        ("AAA1", bars),
        ("AAA2", bars),
        ("AAA3", bars),
        ("AAA5", bars),
        ("AAA6", bars),
        ("AAA7", bars),
        ("AAA8", bars),
    ]);
    let store = InMemoryDataStore::empty();
    let tickers: Vec<String> = [
        "BAD1", "AAA1", "AAA2", "AAA3", "AAA5", "AAA6", "AAA7", "AAA8",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let err = block_on(MarketData::load(&tickers, &api, &store, 1_700_000_000)).unwrap_err();
    assert!(matches!(err, MarketDataError::NotFound { ref symbol } if symbol == "BAD1"));
    assert!(
        api.calls().len() <= MAX_CONCURRENT_UPSTREAM_FETCHES,
        "expected bounded first chunk, got calls: {:?}",
        api.calls()
    );
    assert!(!store.contains("AAA5"));
    assert!(!store.contains("AAA1"));
}

#[test]
fn load_cached_ignores_negative_cache_tombstones() {
    let api = FakePriceApi::with_series(&[]);
    let store = InMemoryDataStore::empty();
    let _ = block_on(MarketData::load(
        &["NOPE".to_string()],
        &api,
        &store,
        1_700_000_000,
    ));

    let md = block_on(MarketData::load_cached(&["NOPE".to_string()], &store)).unwrap();
    assert!(md.bars("NOPE").is_none());
}

#[test]
fn price_source_resolves_gde_with_synthetic_90_90_spy_gld_backfill() {
    assert_eq!(
        PriceSource::resolve("GDE"),
        PriceSource::live("GDE").backfill_portfolio(
            gde_backfill_portfolio(),
            "90% SPY + 90% GLD",
            0.0,
        )
    );
}

#[test]
fn synthesizes_and_stitches_gde_pre_inception_bars_from_spy_gld_and_irx() {
    let live_gde = vec![
        DailyBar {
            date: "2022-03-17".into(),
            close: 25.0,
            adj_close: 20.0, // ratio = 0.80
        },
        DailyBar {
            date: "2022-03-18".into(),
            close: 26.0,
            adj_close: 21.84, // ratio steps to 0.84 (live ETF distribution preserved)
        },
    ];
    // Pre-inception: 2021-03-17 -> 2022-03-17
    // 50/50 SPY+GLD at 1.8x leverage ($9k SPY + $9k GLD, $8k debt at ^IRX 5.0% + 0.25% spread):
    // SPY +10%, GLD +20% -> r_syn = 0.9*0.10 + 0.9*0.20 - 0.8*(0.0525/252)
    let spy_bars = make_bars(&[
        ("2021-03-17", 100.0),
        ("2022-03-17", 110.0),
        ("2022-03-18", 112.0),
    ]);
    let gld_bars = make_bars(&[
        ("2021-03-17", 100.0),
        ("2022-03-17", 120.0),
        ("2022-03-18", 121.0),
    ]);
    let irx_bars = make_bars(&[
        ("2021-03-17", 5.0),
        ("2022-03-17", 5.0),
        ("2022-03-18", 5.0),
    ]);

    let store = InMemoryDataStore::with_entry("GDE", live_gde, 1_700_000_000);
    store.insert("SPY", spy_bars, 1_700_000_000);
    store.insert("GLD", gld_bars, 1_700_000_000);
    store.insert("^IRX", irx_bars, 1_700_000_000);

    let api = FakePriceApi::with_series(&[]);
    let loaded = block_on(MarketData::load(
        &["GDE".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("synthesized GDE load");

    assert!(api.calls().is_empty());
    let bars = &loaded.bars_by_ticker["GDE"];
    assert_eq!(bars.len(), 3);
    assert_eq!(bars[0].date, "2021-03-17");
    assert_eq!(bars[1].date, "2022-03-17");
    assert_eq!(bars[2].date, "2022-03-18");

    // Live GDE bars are completely untouched.
    assert!((bars[1].adj_close - 20.0).abs() < 1e-12);
    assert!((bars[2].adj_close - 21.84).abs() < 1e-12);

    // Pre-inception return matches the 2-slice 1.8x leveraged portfolio (50% SPY / 50% GLD,
    // 0.80x debt financed at ^IRX + 0.25% spread).
    let expected_net = 1.0 + 0.9 * 0.10 + 0.9 * 0.20 - 0.8 * (0.0525 / 252.0);
    let actual_net = bars[1].adj_close / bars[0].adj_close;
    assert!(
        (actual_net - expected_net).abs() < 1e-6,
        "expected net factor {expected_net:.6}, got {actual_net:.6}"
    );

    // Dividend ratio continuity across splice prevents false dividend on inception date.
    assert!((bars[0].adj_close / bars[0].close - 0.80).abs() < 1e-9);
    assert_eq!(
        loaded.coverage_by_ticker["GDE"].proxy_ticker.as_deref(),
        Some("90% SPY + 90% GLD pre-2022-03-17")
    );
}

#[test]
fn load_cached_degrades_gracefully_to_live_gde_when_synthetic_leg_missing() {
    let store = InMemoryDataStore::with_entry(
        "GDE",
        make_bars(&[("2022-03-17", 25.0), ("2022-03-18", 25.5)]),
        1_700_000_000,
    );

    let loaded =
        block_on(MarketData::load_cached(&["GDE".to_string()], &store)).expect("graceful fallback");

    assert_eq!(loaded.bars_by_ticker["GDE"].len(), 2);
    assert_eq!(loaded.coverage_by_ticker["GDE"].proxy_ticker, None);
}

#[test]
fn deduplicates_fetches_when_portfolio_holds_gde_alongside_spy_and_irx() {
    let api = FakePriceApi::with_series(&[
        ("GDE", &[("2022-03-17", 25.0), ("2022-03-18", 26.0)]),
        (
            "SPY",
            &[
                ("2021-03-17", 100.0),
                ("2022-03-17", 110.0),
                ("2022-03-18", 111.0),
            ],
        ),
        (
            "GLD",
            &[
                ("2021-03-17", 100.0),
                ("2022-03-17", 105.0),
                ("2022-03-18", 106.0),
            ],
        ),
        (
            "^IRX",
            &[
                ("2021-03-17", 1.0),
                ("2022-03-17", 1.0),
                ("2022-03-18", 1.0),
            ],
        ),
    ]);
    let store = InMemoryDataStore::empty();

    let loaded = block_on(MarketData::load(
        &["GDE".to_string(), "SPY".to_string(), "^IRX".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("deduplicated load");

    let mut calls = api.calls();
    calls.sort();
    assert_eq!(calls, vec!["GDE", "GLD", "SPY", "^IRX"]);
    assert_eq!(loaded.bars_by_ticker["GDE"].len(), 3);
    assert_eq!(loaded.bars_by_ticker["SPY"].len(), 3);
    assert_eq!(loaded.bars_by_ticker["^IRX"].len(), 3);
}

#[test]
fn price_source_resolves_rsbt_and_rsst_with_portfolio_backfills() {
    assert_eq!(
        PriceSource::resolve("RSBT"),
        PriceSource::live("RSBT").backfill_portfolio(
            rsbt_backfill_portfolio(),
            "100% BND + 100% DBMF",
            0.0,
        )
    );
    assert_eq!(
        PriceSource::resolve("RSST"),
        PriceSource::live("RSST").backfill_portfolio(
            rsst_backfill_portfolio(),
            "100% SPY + 100% DBMF",
            0.0,
        )
    );
}

#[test]
fn stitches_dbmf_staggered_cta_basket_with_fee_addback_and_chains_rsbt_back_to_earliest_fund() {
    let store = InMemoryDataStore::with_entry(
        "RSBT",
        make_bars(&[("2023-02-08", 20.0), ("2023-02-09", 20.5)]),
        1_700_000_000,
    );
    store.insert(
        "BND",
        make_bars(&[
            ("2008-01-02", 75.0),
            ("2010-01-04", 78.0),
            ("2014-04-01", 81.0),
            ("2019-05-08", 80.0),
            ("2023-02-08", 74.0),
            ("2023-02-09", 74.2),
        ]),
        1_700_000_000,
    );
    store.insert(
        "DBMF",
        make_bars(&[
            ("2019-05-08", 25.0),
            ("2023-02-08", 28.0),
            ("2023-02-09", 28.1),
        ]),
        1_700_000_000,
    );
    // Staggered CTA mutual fund launches: RYMFX (2008), AQMIX (2010), PQTIX & ABYIX (2014)
    store.insert(
        "RYMFX",
        make_bars(&[
            ("2008-01-02", 10.0),
            ("2010-01-04", 11.0),
            ("2014-04-01", 12.0),
            ("2019-05-08", 13.0),
        ]),
        1_700_000_000,
    );
    store.insert(
        "AQMIX",
        make_bars(&[
            ("2010-01-04", 10.0),
            ("2014-04-01", 11.5),
            ("2019-05-08", 12.5),
        ]),
        1_700_000_000,
    );
    store.insert(
        "PQTIX",
        make_bars(&[("2014-04-01", 10.0), ("2019-05-08", 11.0)]),
        1_700_000_000,
    );
    store.insert(
        "ABYIX",
        make_bars(&[("2014-04-01", 10.0), ("2019-05-08", 11.2)]),
        1_700_000_000,
    );
    store.insert(
        "^IRX",
        make_bars(&[
            ("2008-01-02", 3.0),
            ("2010-01-04", 0.1),
            ("2014-04-01", 0.05),
            ("2019-05-08", 2.4),
            ("2023-02-08", 4.6),
            ("2023-02-09", 4.6),
        ]),
        1_700_000_000,
    );

    let api = FakePriceApi::with_series(&[]);
    let loaded = block_on(MarketData::load(
        &["DBMF".to_string(), "RSBT".to_string()],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("DBMF + RSBT load with chained staggered CTA synthetic portfolio backfill");

    assert!(api.calls().is_empty());

    // DBMF stitches all the way back to RYMFX's 2008-01-02 start even though AQMIX/PQTIX/ABYIX launch later
    let dbmf_dates: Vec<&str> = loaded.bars_by_ticker["DBMF"]
        .iter()
        .map(|b| b.date.as_str())
        .collect();
    assert_eq!(
        dbmf_dates,
        vec![
            "2008-01-02",
            "2010-01-04",
            "2014-04-01",
            "2019-05-08",
            "2023-02-08",
            "2023-02-09"
        ]
    );
    assert_eq!(
        loaded.coverage_by_ticker["DBMF"].proxy_ticker.as_deref(),
        Some("CTA Mutual Fund Basket (1.35x) pre-2019-05-08")
    );

    // RSBT chains recursively through DBMF's synthetic portfolio back to 2008-01-02
    let rsbt_bars = &loaded.bars_by_ticker["RSBT"];
    let rsbt_dates: Vec<&str> = rsbt_bars.iter().map(|b| b.date.as_str()).collect();
    assert_eq!(
        rsbt_dates,
        vec![
            "2008-01-02",
            "2010-01-04",
            "2014-04-01",
            "2019-05-08",
            "2023-02-08",
            "2023-02-09"
        ]
    );
    assert!((rsbt_bars[4].adj_close - 20.0).abs() < 1e-12);
    assert!((rsbt_bars[5].adj_close - 20.5).abs() < 1e-12);
    assert_eq!(
        loaded.coverage_by_ticker["RSBT"].proxy_ticker.as_deref(),
        Some("100% BND + 100% DBMF pre-2023-02-08")
    );
}

#[test]
fn negative_fee_drag_bps_applies_exact_annual_fee_addback_on_pre_inception_bars() {
    let live = make_bars(&[("2020-01-01", 100.0), ("2020-01-02", 101.0)]);
    // Flat backfill (0% return over 1 year): with -75 bps drag (+0.75%/yr addback),
    // the pre-inception bar 1 year earlier is scaled down by 1.0075^(-1) so forward return is +0.75%.
    let backfill = make_bars(&[("2019-01-01", 100.0), ("2020-01-01", 100.0)]);
    let (stitched, splice_date) =
        stitch_pre_inception_bars(&live, &backfill, -75.0, &SpliceBoundary::LiveInception)
            .expect("stitch with negative fee drag");
    assert_eq!(splice_date, "2020-01-01");
    let forward_return = stitched[1].adj_close / stitched[0].adj_close - 1.0;
    assert!((forward_return - 0.0075).abs() < 1e-4);
}

#[test]
fn load_with_empty_catalog_loads_direct_symbol_without_proxy_swap() {
    let api = FakePriceApi::with_series(&[("GLDM", &[("2024-01-02", 40.0), ("2024-01-03", 41.0)])]);
    let store = InMemoryDataStore::empty();
    let empty_catalog = crate::catalog::AssetCatalog::empty();

    let md = block_on(MarketData::load_with_catalog(
        &["GLDM".to_string()],
        &api,
        &store,
        1_700_000_000,
        FreshnessPolicy::CacheOnly,
        &empty_catalog,
    ))
    .expect("direct GLDM load under empty catalog");

    assert_eq!(api.calls(), vec!["GLDM"]);
    assert_eq!(
        md.coverage_by_ticker
            .get("GLDM")
            .and_then(|c| c.proxy_ticker.as_deref()),
        None
    );
}

#[test]
fn ticker_backfill_stitches_pre_inception_market_ticker_and_stores_raw_series_separately() {
    let api = FakePriceApi::with_series(&[
        ("GLDM", &[("2018-06-26", 12.5), ("2018-06-27", 12.75)]),
        (
            "GLD",
            &[
                ("2004-11-18", 44.38),
                ("2018-06-25", 119.5),
                ("2018-06-26", 120.0),
                ("2018-06-27", 122.4),
            ],
        ),
    ]);
    let store = InMemoryDataStore::empty();
    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert(
        "GLDM".to_string(),
        PriceFeedRule::Stitch {
            source: BackfillSource::Ticker {
                symbol: "GLD".to_string(),
            },
            label: "GLD".to_string(),
            fee_drag_bps: 0.0,
            boundary: SpliceBoundary::LiveInception,
        },
    );
    let catalog = crate::catalog::AssetCatalog::default()
        .with_overrides(&overrides)
        .expect("ticker stitch override should validate");

    let md = block_on(MarketData::load_with_catalog(
        &["GLDM".to_string()],
        &api,
        &store,
        1_700_000_000,
        FreshnessPolicy::CacheOnly,
        &catalog,
    ))
    .expect("ticker pre-inception stitch should load");

    // Both raw series are stored un-stitched under their own keys
    assert_eq!(store.entries.borrow().get("GLDM").unwrap().bars.len(), 2);
    assert_eq!(store.entries.borrow().get("GLD").unwrap().bars.len(), 4);

    let bars = &md.bars_by_ticker["GLDM"];
    let dates: Vec<&str> = bars.iter().map(|b| b.date.as_str()).collect();
    assert_eq!(
        dates,
        vec!["2004-11-18", "2018-06-25", "2018-06-26", "2018-06-27"]
    );
    // Live GLDM tail is preserved verbatim
    assert!((bars[2].adj_close - 12.5).abs() < 1e-12);
    assert!((bars[3].adj_close - 12.75).abs() < 1e-12);
    assert_eq!(
        md.coverage_by_ticker["GLDM"].proxy_ticker.as_deref(),
        Some("GLD pre-2018-06-26")
    );
}

#[test]
fn onchain_defillama_backfill_stores_raw_series_separately_and_can_be_disabled_via_direct_rule() {
    let addr = "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083";
    let dl_sym = "dl:coingecko:derive";
    let mut primary = PriceSeries::new(
        addr,
        Some("DRV (Base)".to_string()),
        Some("USD".to_string()),
        make_bars(&[("2026-10-12", 0.50), ("2026-10-13", 0.52)]),
        1_797_000_000,
    );
    primary.metadata.coingecko_id = Some("derive".to_string());

    let dl_series = PriceSeries::new(
        dl_sym,
        Some("DefiLlama (derive)".to_string()),
        Some("USD".to_string()),
        make_bars(&[("2025-01-15", 0.25), ("2026-10-12", 0.50)]),
        1_797_000_000,
    );

    let api = FakePriceApi {
        responses: HashMap::from([(addr.to_string(), primary), (dl_sym.to_string(), dl_series)]),
        calls: RefCell::new(Vec::new()),
    };
    let store = InMemoryDataStore::empty();

    // Default catalog auto-fetches dl:coingecko:derive into its own store key and stitches pre-inception
    let stitched = block_on(MarketData::load(
        &[addr.to_string()],
        &api,
        &store,
        1_797_000_000,
    ))
    .expect("auto DefiLlama stitch should succeed");

    assert_eq!(store.entries.borrow().get(addr).unwrap().bars.len(), 2);
    assert_eq!(store.entries.borrow().get(dl_sym).unwrap().bars.len(), 2);
    assert_eq!(stitched.bars_by_ticker[addr].len(), 3);
    assert_eq!(
        stitched.coverage_by_ticker[addr].proxy_ticker.as_deref(),
        Some("DefiLlama (derive) pre-2026-10-12")
    );

    // Direct override uses the untouched raw GeckoTerminal bars without DefiLlama stitching
    let mut direct_overrides = std::collections::BTreeMap::new();
    direct_overrides.insert(addr.to_string(), PriceFeedRule::Direct);
    let direct_catalog = crate::catalog::AssetCatalog::default()
        .with_overrides(&direct_overrides)
        .expect("direct override should validate");

    let raw_only = block_on(MarketData::load_with_catalog(
        &[addr.to_string()],
        &api,
        &store,
        1_797_000_060,
        FreshnessPolicy::CacheOnly,
        &direct_catalog,
    ))
    .expect("direct load should succeed from cache");
    assert_eq!(raw_only.bars_by_ticker[addr].len(), 2);
    assert_eq!(raw_only.coverage_by_ticker[addr].proxy_ticker, None);
}

#[test]
fn cold_cache_allows_starter_sized_portfolios_and_enforces_max_uncached_budget() {
    let sample_bars = &[("2024-01-02", 100.0), ("2024-01-03", 101.0)];
    let symbols: Vec<String> = (1..=17).map(|i| format!("SYM{i}")).collect();
    let pairs: Vec<(&str, &[(&str, f64)])> = symbols
        .iter()
        .map(|s| (s.as_str(), sample_bars.as_slice()))
        .collect();
    let api = FakePriceApi::with_series(&pairs);
    let store = InMemoryDataStore::empty();

    // 11 uncached tickers (e.g. Blended 80/20 + ^IRX on a cold KV) must succeed
    let md = block_on(MarketData::load(
        &symbols[..11],
        &api,
        &store,
        1_700_000_000,
    ))
    .expect("11 uncached traditional tickers should stay within cold-fetch budget");
    assert_eq!(md.bars_by_ticker.len(), 11);

    // 17 uncached tickers in one fresh store must trip FetchBudgetExceeded
    let empty_store = InMemoryDataStore::empty();
    let err = block_on(MarketData::load(
        &symbols,
        &api,
        &empty_store,
        1_700_000_000,
    ))
    .expect_err("17 uncached tickers must exceed cold-fetch budget");
    assert!(matches!(
        err,
        MarketDataError::FetchBudgetExceeded {
            requested: 17,
            limit: MAX_UNCACHED_FETCHES_PER_REQUEST
        }
    ));
}

#[test]
fn portfolio_backfills_sharing_display_label_do_not_collide_within_a_request() {
    use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};

    let make_p = |sym: &str| Portfolio {
        name: "Custom Portfolio".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: sym.to_string(),
            },
            weight: 100.0,
        }],
        strategies: Vec::new(),
    };

    let mut overrides = std::collections::BTreeMap::new();
    overrides.insert(
        "ETFA".to_string(),
        PriceFeedRule::Stitch {
            source: BackfillSource::Portfolio {
                portfolio: Box::new(make_p("LEGA")),
                inception_mode: InceptionMode::CommonStart,
            },
            label: "Shared Label".to_string(),
            fee_drag_bps: 0.0,
            boundary: SpliceBoundary::LiveInception,
        },
    );
    overrides.insert(
        "ETFB".to_string(),
        PriceFeedRule::Stitch {
            source: BackfillSource::Portfolio {
                portfolio: Box::new(make_p("LEGB")),
                inception_mode: InceptionMode::CommonStart,
            },
            label: "Shared Label".to_string(),
            fee_drag_bps: 0.0,
            boundary: SpliceBoundary::LiveInception,
        },
    );
    let catalog = AssetCatalog::empty()
        .with_overrides(&overrides)
        .expect("distinct portfolio backfills with identical label must validate");

    // LEGA doubles before inception (+100%); LEGB halves (-50%).
    let api = FakePriceApi::with_series(&[
        ("ETFA", &[("2024-01-04", 100.0), ("2024-01-05", 101.0)]),
        ("ETFB", &[("2024-01-04", 100.0), ("2024-01-05", 101.0)]),
        (
            "LEGA",
            &[
                ("2024-01-02", 50.0),
                ("2024-01-03", 75.0),
                ("2024-01-04", 100.0),
            ],
        ),
        (
            "LEGB",
            &[
                ("2024-01-02", 200.0),
                ("2024-01-03", 150.0),
                ("2024-01-04", 100.0),
            ],
        ),
        (
            "^IRX",
            &[
                ("2024-01-02", 0.0),
                ("2024-01-03", 0.0),
                ("2024-01-04", 0.0),
            ],
        ),
    ]);
    let store = InMemoryDataStore::empty();
    let md = block_on(MarketData::load_with_catalog(
        &["ETFA".to_string(), "ETFB".to_string()],
        &api,
        &store,
        1_705_000_000,
        FreshnessPolicy::CacheOnly,
        &catalog,
    ))
    .expect("load should succeed");

    let a_start = md.bars_by_ticker["ETFA"]
        .first()
        .expect("ETFA bars")
        .adj_close;
    let b_start = md.bars_by_ticker["ETFB"]
        .first()
        .expect("ETFB bars")
        .adj_close;
    assert!(
        (a_start - 50.0).abs() < 1e-6,
        "ETFA should reflect LEGA's +100% pre-inception run (start=50), got {a_start}"
    );
    assert!(
        (b_start - 200.0).abs() < 1e-6,
        "ETFB should reflect LEGB's -50% pre-inception run (start=200), got {b_start}"
    );
}

#[test]
fn enforces_total_source_symbol_cap_and_defillama_weighted_subrequest_budget() {
    let sample_bars = &[("2024-01-02", 100.0), ("2024-01-03", 101.0)];

    // 1. Expanding past MAX_TOTAL_SOURCE_SYMBOLS fails before hitting store/API
    let many: Vec<String> = (0..=MAX_TOTAL_SOURCE_SYMBOLS)
        .map(|i| format!("S{i}"))
        .collect();
    let api = FakePriceApi::with_series(&[]);
    let store = InMemoryDataStore::empty();
    let cap_err = block_on(MarketData::load_with_catalog(
        &many,
        &api,
        &store,
        1_700_000_000,
        FreshnessPolicy::CacheOnly,
        &AssetCatalog::empty(),
    ))
    .expect_err("exceeding MAX_TOTAL_SOURCE_SYMBOLS must fail");
    assert!(matches!(
        cap_err,
        MarketDataError::FetchBudgetExceeded {
            limit: MAX_TOTAL_SOURCE_SYMBOLS,
            ..
        }
    ));

    // 2. 13 uncached dl:coingecko:* feeds (weight 13 * 3 = 39 > 36) must be blocked even though
    //    13 <= MAX_UNCACHED_FETCHES_PER_REQUEST (16).
    let dl_syms: Vec<String> = (1..=13)
        .map(|i| format!("dl:coingecko:token-{i}"))
        .collect();
    let pairs: Vec<(&str, &[(&str, f64)])> = dl_syms
        .iter()
        .map(|s| (s.as_str(), sample_bars.as_slice()))
        .collect();
    let dl_api = FakePriceApi::with_series(&pairs);
    let dl_err = block_on(MarketData::load_with_catalog(
        &dl_syms,
        &dl_api,
        &InMemoryDataStore::empty(),
        1_700_000_000,
        FreshnessPolicy::CacheOnly,
        &AssetCatalog::empty(),
    ))
    .expect_err("13 uncached DefiLlama feeds must exceed weighted subrequest budget");
    assert!(matches!(
        dl_err,
        MarketDataError::FetchBudgetExceeded { .. }
    ));
    assert!(
        dl_api.calls().is_empty(),
        "API must not be called when weighted budget is exceeded"
    );
}
