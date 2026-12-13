use super::*;
use crate::benchmarks::all_benchmark_tickers;
use crate::models::TickerCoverage;
use crate::test_support::make_bars;

fn flat_portfolio(allocs: &[(&str, f64)], rebalance_pct: Option<f64>) -> Portfolio {
    let inputs: Vec<AllocationInput> = allocs
        .iter()
        .map(|(t, w)| AllocationInput {
            ticker: (*t).to_string(),
            weight: *w,
        })
        .collect();
    Portfolio::from_flat("Test Portfolio", &inputs, rebalance_pct)
}

#[test]
fn validates_allocations_sum_to_100() {
    let bad = BacktestRequest {
        portfolio: flat_portfolio(&[("VT", 60.0), ("GLDM", 30.0)], Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(validate_portfolio_request(&bad).is_err());

    let good = BacktestRequest {
        portfolio: flat_portfolio(&[("vt", 60.0), ("gldm", 30.0), ("ibit", 10.0)], Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let norm = validate_portfolio_request(&good).unwrap();
    let tickers: Vec<String> = norm
        .effective_leaf_allocations()
        .into_iter()
        .map(|a| a.ticker)
        .collect();
    assert_eq!(tickers, vec!["GLDM", "IBIT", "VT"]);
}

#[test]
fn backtest_request_required_tickers_deduplicates_portfolio_benchmarks_and_irx() {
    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 60.0), ("GLDM", 40.0)], None),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let validated = validate_portfolio_request(&req).unwrap();
    let tickers = req.required_tickers(&validated);
    assert_eq!(tickers, vec!["GLDM", "SPY", "VT", "AOR", "QQQ", "^IRX"]);

    let minimal = BacktestRequest {
        include_benchmarks: false,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 4.0 },
        ..req
    };
    assert_eq!(minimal.required_tickers(&validated), vec!["GLDM", "SPY"]);
}

#[test]
fn triggers_rebalance_at_three_percent_drift() {
    // 50/50 portfolio between A and B.
    // Day 0: A=100, B=100 -> 5000 each -> 50/50
    // Day 1: A=108, B=100 -> A=5400, B=5000, total=10400 -> A=51.92% (drift 1.92% < 3%, NO rebalance)
    // Day 2: A=115, B=100 -> A=5750, B=5000, total=10750 -> A=53.49% (drift 3.49% >= 3%, REBALANCE!)
    //   After rebalance: A=5375 (46.73913 shares), B=5375 (53.75 shares)
    // Day 3: A=100, B=100 -> A=4673.913, B=5375 -> total=10048.913 (rebalancing locked in profit!)
    let bars = HashMap::from([
        (
            "A".into(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 108.0),
                ("2024-01-04", 115.0),
                ("2024-01-05", 100.0),
            ]),
        ),
        (
            "B".into(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 100.0),
                ("2024-01-04", 100.0),
                ("2024-01-05", 100.0),
            ]),
        ),
    ]);
    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("A", 50.0), ("B", 50.0)], Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).unwrap();
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .unwrap();
    let events = resp.portfolio.rebalance_events;

    // Day 1 drift is +1.92% (<3%, no rebalance)
    // Day 2 drift is +3.49% (>=3%, rebalance #1)
    // Day 3 drops back to 100 -> A weight is 46.51%, drift -3.49% (>=3%, rebalance #2)
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].date, "2024-01-04");
    assert_eq!(events[0].triggers[0].label(), "A");
    assert!(events[0].triggers[0].drift_pct().expect("drift") > 3.0);
    assert_eq!(events[1].date, "2024-01-05");
    assert!(events[1].triggers[0].drift_pct().expect("drift").abs() > 3.0);
    assert!((resp.portfolio.metrics.final_value - 10_048.91304347826).abs() < 1e-6);
}

#[test]
fn starts_from_youngest_ticker_and_computes_metrics() {
    let mut bars = HashMap::new();
    bars.insert(
        "OLD".into(),
        make_bars(&[
            ("2023-01-01", 80.0),
            ("2024-01-01", 100.0),
            ("2024-07-01", 120.0),
            ("2025-01-01", 110.0),
        ]),
    );
    bars.insert(
        "YOUNG".into(),
        make_bars(&[
            ("2024-01-01", 50.0),
            ("2024-07-01", 50.0),
            ("2025-01-01", 60.0),
        ]),
    );
    bars.insert(
        "VT".into(),
        make_bars(&[
            ("2023-01-01", 90.0),
            ("2024-01-01", 100.0),
            ("2024-07-01", 110.0),
            ("2025-01-01", 121.0),
        ]),
    );

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("OLD", 50.0), ("YOUNG", 50.0)], Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).unwrap();
    let res = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .unwrap();

    assert_eq!(res.limiting_ticker, "YOUNG");
    assert_eq!(res.start_date, "2024-01-01");
    assert_eq!(res.end_date, "2025-01-01");
    assert_eq!(res.benchmarks.len(), 1);
    assert_eq!(res.benchmarks[0].ticker, "VT");
    // VT went 100 -> 121 over 366 days (~1.002 years) -> CAGR ~ 20.95%
    assert!((res.benchmarks[0].metrics.total_return - 0.21).abs() < 1e-6);
    assert!((res.benchmarks[0].metrics.max_drawdown - 0.0).abs() < 1e-9);
}

#[test]
fn rejects_excessive_allocations_and_unbounded_capital() {
    let too_many: Vec<AllocationInput> = (0..=MAX_PORTFOLIO_ALLOCATIONS)
        .map(|i| AllocationInput {
            ticker: format!("T{i}"),
            weight: 100.0 / ((MAX_PORTFOLIO_ALLOCATIONS + 1) as f64),
        })
        .collect();
    let req = BacktestRequest {
        portfolio: Portfolio::from_flat("Too Many", &too_many, Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(validate_portfolio_request(&req).is_err());

    let huge_cap = BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
        initial_capital: 1e30,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(validate_portfolio_request(&huge_cap).is_err());
}

#[test]
fn rejects_invalid_or_inverted_dates_and_subnormal_capital_during_validation() {
    let base_req = |start: Option<&str>, end: Option<&str>, capital: f64| BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
        initial_capital: capital,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: start.map(str::to_string),
        end_date: end.map(str::to_string),
        price_feeds: std::collections::BTreeMap::new(),
    };

    assert!(matches!(
        validate_portfolio_request(&base_req(Some("not-a-date"), None, 10_000.0)),
        Err(BacktestError::InvalidDate {
            field: "start_date",
            ..
        })
    ));
    assert!(matches!(
        validate_portfolio_request(&base_req(None, Some("2025-99-99"), 10_000.0)),
        Err(BacktestError::InvalidDate {
            field: "end_date",
            ..
        })
    ));
    assert!(matches!(
        validate_portfolio_request(&base_req(Some("2025-01-01"), Some("2024-01-01"), 10_000.0)),
        Err(BacktestError::Validation(_))
    ));
    assert!(matches!(
        validate_portfolio_request(&base_req(None, None, 1e-323)),
        Err(BacktestError::Validation(_))
    ));
}

#[test]
fn caps_serialized_rebalance_events_while_preserving_true_rebalance_count() {
    let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
    let days = MAX_REBALANCE_EVENTS + 20;
    let mut a_bars = Vec::with_capacity(days);
    let mut b_bars = Vec::with_capacity(days);
    for i in 0..days {
        let d = (start + chrono::Duration::days(i as i64))
            .format("%Y-%m-%d")
            .to_string();
        // Alternate price swings so every trading day drifts well beyond 0.1%
        let pa = if i % 2 == 0 { 100.0 } else { 110.0 };
        a_bars.push(DailyBar {
            date: d.clone(),
            close: pa,
            adj_close: pa,
        });
        b_bars.push(DailyBar {
            date: d,
            close: 100.0,
            adj_close: 100.0,
        });
    }
    let expected_last_date = a_bars.last().unwrap().date.clone();
    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("A", 50.0), ("B", 50.0)], Some(0.1)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let bars = HashMap::from([("A".into(), a_bars), ("B".into(), b_bars)]);
    let spec = validate_portfolio_request(&req).unwrap();
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .unwrap();
    assert_eq!(resp.portfolio.rebalance_count, days - 1);
    assert_eq!(resp.portfolio.rebalance_events.len(), MAX_REBALANCE_EVENTS);
    assert_eq!(
        resp.portfolio.rebalance_events.last().unwrap().date,
        expected_last_date,
        "when capped, rebalance_events must retain the most recent events"
    );
}

#[test]
fn emits_only_standard_market_benchmarks() {
    let mut bars_by_ticker = HashMap::new();
    let mut coverage = HashMap::new();
    let dates = ["2024-01-02", "2024-01-03", "2024-01-04"];

    for ticker in ["VT", "AOR", "SPY", "QQQ"] {
        bars_by_ticker.insert(
            ticker.to_string(),
            dates
                .iter()
                .enumerate()
                .map(|(i, &d)| DailyBar {
                    date: d.to_string(),
                    close: 100.0 + i as f64,
                    adj_close: 100.0 + i as f64,
                })
                .collect(),
        );
        coverage.insert(
            ticker.to_string(),
            TickerCoverage {
                ticker: ticker.to_string(),
                proxy_ticker: None,
                name: Some(ticker.to_string()),
                first_date: dates[0].to_string(),
                last_date: dates[2].to_string(),
                total_rows: dates.len(),
                origin: crate::models::DataOrigin::Cache,
            },
        );
    }

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 100.0)], Some(3.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).unwrap();
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData {
            bars_by_ticker,
            coverage_by_ticker: coverage,
        },
    )
    .unwrap();

    let tickers: Vec<&str> = resp.benchmarks.iter().map(|b| b.ticker.as_str()).collect();
    assert_eq!(tickers, vec!["VT", "AOR", "SPY", "QQQ"]);
    assert_eq!(all_benchmark_tickers(), vec!["VT", "AOR", "SPY", "QQQ"]);
}

#[test]
fn runs_recursive_portfolio_with_dca_and_populates_dual_twr_and_dollar_series() {
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

    let mut bars = HashMap::new();
    bars.insert(
        "SPY".to_string(),
        make_bars(&[
            ("2024-01-30", 100.0),
            ("2024-01-31", 100.0),
            ("2024-02-01", 100.0),
            ("2024-02-02", 110.0),
        ]),
    );
    bars.insert(
        "GLDM".to_string(),
        make_bars(&[
            ("2024-01-30", 100.0),
            ("2024-01-31", 100.0),
            ("2024-02-01", 100.0),
            ("2024-02-02", 100.0),
        ]),
    );

    let port_b = Portfolio {
        name: "B".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "SPY".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![],
    };
    let port_c = Portfolio {
        name: "C".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "GLDM".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![],
    };
    let root = Portfolio {
        name: "50/50 B+C + DCA".to_string(),
        slices: vec![
            PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(port_b),
                },
                weight: 50.0,
            },
            PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(port_c),
                },
                weight: 50.0,
            },
        ],
        strategies: vec![
            Strategy::DriftBandRebalance {
                name: "Drift Band ±2%".to_string(),
                threshold_pct: 2.0,
            },
            Strategy::Dca {
                name: "Monthly +$1k".to_string(),
                direction: CashFlowDirection::Contribute,
                amount: 1_000.0,
                frequency: DcaFrequency::Monthly,
            },
        ],
    };

    let req = BacktestRequest {
        portfolio: root,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid recursive request");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("backtest");

    let dca = resp.dca_summary.expect("dca_summary present");
    assert!((dca.total_contributed - 1_000.0).abs() < 1e-6);
    assert!((dca.net_invested - 11_000.0).abs() < 1e-6);
    // Day 2 adds $1,000 -> $5,500 SPY + $5,500 GLDM; Day 3 SPY +10% -> $6,050 + $5,500 = $11,550
    assert!((dca.ending_value - 11_550.0).abs() < 1e-6);
    // TWR stays at $10,500 (+5% return undistorted by the $1,000 contribution!)
    assert!((resp.portfolio.metrics.final_value - 10_500.0).abs() < 1e-6);
    // SPY benchmark DCA also received the exact same +$1,000 on Feb 1 -> $11,000 * 1.10 = $12,100
    assert!((dca.benchmark_ending_values["SPY"] - 12_100.0).abs() < 1e-6);
    assert!(
        resp.portfolio
            .rebalance_events
            .iter()
            .any(|e| !e.trades.is_empty()),
        "rebalance events should expose netted trades"
    );
}

#[test]
fn subportfolio_trend_strategy_reduces_drawdown_in_downtrend() {
    use crate::models::TrendRebalanceFreq;
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::Strategy;

    let bars = HashMap::from([(
        "SPY".to_string(),
        make_bars(&[
            ("2024-01-02", 100.0),
            ("2024-01-03", 95.0),
            ("2024-01-04", 90.0),
            ("2024-01-05", 70.0),
            ("2024-01-08", 50.0),
        ]),
    )]);

    let trend_spec = Portfolio {
        name: "SPY Trend".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "SPY".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![Strategy::TrendFollowing {
            name: "Fast Trend".to_string(),
            fast_lookback_days: 1,
            slow_lookback_days: 2,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };

    let req = BacktestRequest {
        portfolio: trend_spec,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    // Day 1 (95): fast(1d) turns negative -> 50% cash ($4,750 cash + $4,750 SPY).
    // Day 2 (90): both fast(1d) and slow(2d) negative -> exits remaining SPY at $9,250 total,
    // avoiding the crash to 50 (-50% buy-and-hold vs -7.5% trend!).
    assert!(
        resp.portfolio.metrics.max_drawdown > -0.10,
        "expected trend to cap drawdown near -7.5%, got {}",
        resp.portfolio.metrics.max_drawdown
    );
    assert!((resp.portfolio.metrics.final_value - 9_250.0).abs() < 1e-6);
}

#[test]
fn trend_strategy_uses_pre_start_price_history_when_window_starts_later() {
    use crate::models::TrendRebalanceFreq;
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::Strategy;

    // SPY has pre-start downtrend history (2024-01-02..04); YOUNG only starts 2024-01-05
    let bars = HashMap::from([
        (
            "SPY".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 95.0),
                ("2024-01-04", 90.0),
                ("2024-01-05", 85.0), // sim start: SPY is already below both 1d (90) and 2d (95)
                ("2024-01-08", 50.0), // crashes -41% next day -> trend should already be 100% cash!
            ]),
        ),
        (
            "YOUNG".to_string(),
            make_bars(&[("2024-01-05", 100.0), ("2024-01-08", 100.0)]),
        ),
    ]);

    let trend_sleeve = Portfolio {
        name: "SPY Trend".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "SPY".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![Strategy::TrendFollowing {
            name: "Trend 1/2".to_string(),
            fast_lookback_days: 1,
            slow_lookback_days: 2,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };

    let root = Portfolio {
        name: "50/50 Blend".to_string(),
        slices: vec![
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "YOUNG".to_string(),
                },
                weight: 50.0,
            },
            PortfolioSlice {
                target: AllocationTarget::Portfolio {
                    portfolio: Box::new(trend_sleeve),
                },
                weight: 50.0,
            },
        ],
        strategies: vec![],
    };

    let req = BacktestRequest {
        portfolio: root,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    // On 2024-01-05 (day 0), SPY Trend sees pre-start bars 100->95->90->85 and exits to 100% cash
    // immediately, so on 2024-01-08 when SPY drops 85->50, portfolio value remains $10,000!
    assert!(
        (resp.portfolio.metrics.final_value - 10_000.0).abs() < 1e-6,
        "expected $10,000 with pre-start lookback, got {}",
        resp.portfolio.metrics.final_value
    );
}

#[test]
fn historical_irx_curve_drives_time_varying_cash_yield_and_sharpe() {
    use crate::models::TrendRebalanceFreq;
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::Strategy;

    // SPY falls continuously so Trend immediately exits to 100% cash on day 0 using pre-start bars.
    // ^IRX jumps from 0% to 10% partway through (with a bond-holiday gap on 2024-01-08 to verify forward-fill).
    let bars = HashMap::from([
        (
            "SPY".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 95.0),
                ("2024-01-04", 90.0),
                ("2024-01-05", 85.0), // sim start: exits to 100% cash immediately
                ("2024-01-08", 80.0), // bond holiday -> forward-fills 2024-01-05 ^IRX (0%)
                ("2024-01-09", 78.0), // ^IRX = 10%
                ("2024-01-10", 76.0), // earns overnight 10%/252 on cash!
            ]),
        ),
        (
            "^IRX".to_string(),
            make_bars(&[
                ("2024-01-05", 0.0),
                ("2024-01-09", 10.0),
                ("2024-01-10", 10.0),
            ]),
        ),
    ]);

    let spec_input = Portfolio {
        name: "Cash Trend".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "SPY".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![Strategy::TrendFollowing {
            name: "Trend 1/2".to_string(),
            fast_lookback_days: 1,
            slow_lookback_days: 2,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };

    let hist_req = BacktestRequest {
        portfolio: spec_input.clone(),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: Some("2024-01-05".to_string()),
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let fixed_req = BacktestRequest {
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        ..hist_req.clone()
    };

    let irx_bars = bars.get(RISK_FREE_RATE_TICKER).map(Vec::as_slice);
    let hist_spec = validate_portfolio_request(&hist_req).expect("valid");
    let hist_resp = run_portfolio_backtest(
        &hist_req,
        hist_spec,
        RiskFreeSchedule::from_rate(hist_req.risk_free_rate, irx_bars),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("hist run");

    let fixed_spec = validate_portfolio_request(&fixed_req).expect("valid");
    let fixed_resp = run_portfolio_backtest(
        &fixed_req,
        fixed_spec,
        RiskFreeSchedule::from_rate(fixed_req.risk_free_rate, irx_bars),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("fixed run");

    assert_eq!(hist_resp.risk_free_rate, RiskFreeRate::Historical);
    assert_eq!(
        fixed_resp.risk_free_rate,
        RiskFreeRate::Fixed { rate_pct: 0.0 }
    );
    // On 2024-01-05..09, ^IRX was 0% (including bond holiday 2024-01-08); only 2024-01-09 -> 2024-01-10 earns 10%/252!
    let expected_final = 10_000.0 * (1.0 + 0.10 / 252.0);
    assert!(
        (hist_resp.portfolio.metrics.final_value - expected_final).abs() < 1e-4,
        "expected {expected_final}, got {}",
        hist_resp.portfolio.metrics.final_value
    );
    // Series exposes daily rf_pct for frontend rebasing
    assert_eq!(hist_resp.series[0].rf_pct, Some(0.0));
    assert_eq!(hist_resp.series[1].rf_pct, Some(0.0)); // forward-filled on bond holiday
    assert_eq!(hist_resp.series[2].rf_pct, Some(10.0));
    // Effective average rf over [0, 0, 10, 10] = 5.0%
    assert!((hist_resp.risk_free_rate_pct - 5.0).abs() < 1e-6);
    // Fixed 0% earned $0 interest
    assert!((fixed_resp.portfolio.metrics.final_value - 10_000.0).abs() < 1e-6);
}

#[test]
fn dca_money_weighted_metrics_cushion_drawdown_and_compute_exact_xirr_on_rebound() {
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

    // Price drops -50% on a month boundary (where +$10,000 DCA fires), then rebounds back to 100.
    // TWR CAGR is 0% (100 -> 50 -> 100) and TWR Max DD is -50%.
    // With +$10,000 invested at the bottom (price 50):
    //   - At trough: balance = $5,000 + $10,000 = $15,000 (wait: after deposit it's $15k, before deposit on prior day it's $5k;
    //     let's put an intermediate day at 75 then 50 on Feb 1 so DCA cushions the trough!).
    let bars = HashMap::from([(
        "SPY".to_string(),
        make_bars(&[
            ("2024-01-31", 100.0), // $10,000 initial (100 shares)
            ("2024-02-01", 50.0), // drops -50% -> $5,000 + $10,000 DCA = $15,000 (300 shares total!)
            ("2025-01-31", 100.0), // rebounds to 100 -> 300 shares = $30,000 on $20,000 invested!
        ]),
    )]);

    let root = Portfolio {
        name: "SPY Dip DCA".to_string(),
        slices: vec![PortfolioSlice {
            target: AllocationTarget::Ticker {
                symbol: "SPY".to_string(),
            },
            weight: 100.0,
        }],
        strategies: vec![Strategy::Dca {
            name: "Monthly +$10k".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 10_000.0,
            frequency: DcaFrequency::Monthly,
        }],
    };

    let req = BacktestRequest {
        portfolio: root,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    // Time-weighted: 100 -> 50 -> 100 => 0% CAGR, -50% Max DD
    assert!(resp.portfolio.metrics.cagr.abs() < 1e-6);
    assert!((resp.portfolio.metrics.max_drawdown + 0.50).abs() < 1e-6);

    let dca = resp.dca_summary.expect("dca_summary present");
    let mw = dca
        .money_weighted_metrics
        .expect("money_weighted_metrics present");

    // Money-weighted: $10k on Jan 31 + $10k on Feb 1 + $10k on Jan 31 2025?
    // Wait: 2025-01-31 is ALSO a new month relative to 2024-02-01 -> +$10k on 2025-01-31 too ($40k ending on $30k invested!).
    // Either way, money-weighted XIRR must be strongly positive (> +40%!) and dollar Max DD cushioned (> -50%, in fact 0% since $10k -> $15k -> $40k!).
    assert!(
        mw.cagr > 0.40,
        "expected strong positive XIRR from dip-buying, got {}",
        mw.cagr
    );
    assert!(
        mw.max_drawdown > resp.portfolio.metrics.max_drawdown,
        "expected DCA inflows to cushion dollar max drawdown ({} vs TWR {})",
        mw.max_drawdown,
        resp.portfolio.metrics.max_drawdown
    );
    let expected_mw_sharpe = resp.portfolio.metrics.sharpe_ratio
        + (mw.cagr - resp.portfolio.metrics.cagr) / resp.portfolio.metrics.annualized_volatility;
    assert!(
        mw.sharpe_ratio > resp.portfolio.metrics.sharpe_ratio
            && (mw.sharpe_ratio - expected_mw_sharpe).abs() < 1e-9,
        "expected XIRR-adjusted MW Sharpe ({expected_mw_sharpe}), got {} (TWR {})",
        mw.sharpe_ratio,
        resp.portfolio.metrics.sharpe_ratio
    );
    assert!(
        (mw.annualized_volatility - resp.portfolio.metrics.annualized_volatility).abs() < 1e-12
    );
    assert!((mw.final_value - dca.ending_value).abs() < 1e-6);
    assert!(resp.series.iter().all(|pt| pt.dca_dd.is_some()));

    // Direct algebraic check on compute_xirr: $10k for 2y + $10k for 1y = $30k -> r = (-1 + sqrt(13))/2 ≈ 30.2776%
    let xirr = compute_xirr(
        &[("2022-01-01", 10_000.0), ("2023-01-01", 10_000.0)],
        "2024-01-01",
        30_000.0,
    )
    .expect("exact xirr");
    let expected = (-1.0 + 13.0_f64.sqrt()) / 2.0 - 1.0;
    assert!(
        (xirr - expected).abs() < 1e-3,
        "expected XIRR ~{expected:.4}, got {xirr:.4}"
    );
}

#[test]
fn emits_full_benchmark_history_outside_portfolio_window_when_unaligned() {
    // Portfolio ticker YOUNG starts in 2024, while benchmark SPY starts in 2020.
    // With align_to_benchmarks = false and no date filters, series must include all
    // available SPY dates so the frontend can filter the graph to any date range client-side.
    let bars = HashMap::from([
        (
            "YOUNG".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-03", 105.0),
                ("2024-01-04", 110.0),
            ]),
        ),
        (
            "SPY".to_string(),
            make_bars(&[
                ("2020-01-02", 300.0),
                ("2022-01-03", 450.0),
                ("2024-01-02", 470.0),
                ("2024-01-03", 475.0),
                ("2024-01-04", 480.0),
            ]),
        ),
    ]);

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("YOUNG", 100.0)], None),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 2.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(2.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    // Portfolio metadata still reflects YOUNG's actual window
    assert_eq!(resp.start_date, "2024-01-02");
    assert_eq!(resp.end_date, "2024-01-04");

    // Portfolio series covers YOUNG's actual window; benchmark_series carries full SPY history back to 2020-01-02
    assert_eq!(resp.series.len(), 3);
    assert_eq!(resp.series[0].date, "2024-01-02");
    assert_eq!(resp.benchmark_series.len(), 5);
    assert_eq!(resp.benchmark_series[0].date, "2020-01-02");
    assert!(resp.benchmark_series[0].benchmarks.contains_key("SPY"));
    assert_eq!(resp.benchmark_series[0].rf_pct, Some(2.0));
    // SPY benchmark metadata reflects its own full history
    let spy = resp
        .benchmarks
        .iter()
        .find(|b| b.ticker == "SPY")
        .expect("SPY benchmark");
    assert_eq!(spy.start_date, "2020-01-02");
    assert_eq!(spy.end_date, "2024-01-04");
    assert!(!spy.same_window);
}

#[test]
fn dca_contributions_do_not_increment_rebalance_count_when_rebalance_strategy_does_not_trigger() {
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};

    // 50/50 AAA/BBB with ±5% Drift Band Rebalance AND Weekly +$100 DCA across 4 weeks:
    // - Weeks 2 and 3 keep prices flat (0% drift) while weekly +$100 DCA deposits fire.
    // - Week 4 moves AAA up +30% (breaching the ±5% drift band -> 1 real rebalance).
    // Requirement: DCA cash-flow deployments must NOT inflate rebalance_count or rebalance_events.
    let bars = HashMap::from([
        (
            "AAA".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0), // Week 1 (sim start)
                ("2024-01-08", 100.0), // Week 2: DCA fires, 0% drift
                ("2024-01-15", 100.0), // Week 3: DCA fires, 0% drift
                ("2024-01-22", 130.0), // Week 4: DCA fires AND ±5% drift breached!
            ]),
        ),
        (
            "BBB".to_string(),
            make_bars(&[
                ("2024-01-02", 100.0),
                ("2024-01-08", 100.0),
                ("2024-01-15", 100.0),
                ("2024-01-22", 100.0),
            ]),
        ),
    ]);

    let root = Portfolio {
        name: "50/50 Drift + DCA".to_string(),
        slices: vec![
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "AAA".to_string(),
                },
                weight: 50.0,
            },
            PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "BBB".to_string(),
                },
                weight: 50.0,
            },
        ],
        strategies: vec![
            Strategy::DriftBandRebalance {
                name: "Drift ±5%".to_string(),
                threshold_pct: 5.0,
            },
            Strategy::Dca {
                name: "Weekly +$100 DCA".to_string(),
                direction: CashFlowDirection::Contribute,
                amount: 100.0,
                frequency: DcaFrequency::Weekly,
            },
        ],
    };

    let req = BacktestRequest {
        portfolio: root,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    // All 3 weekly DCA contributions ($300 total) were invested
    let dca = resp.dca_summary.expect("dca_summary present");
    assert!((dca.total_contributed - 300.0).abs() < 1e-6);

    // Only the single ±5% drift-band execution on 2024-01-22 counts as a rebalance
    assert_eq!(
        resp.portfolio.rebalance_count, 1,
        "expected only 1 drift-band rebalance (not 3 DCA deposits), got {}",
        resp.portfolio.rebalance_count
    );
    assert_eq!(resp.portfolio.rebalance_events.len(), 1);
    assert_eq!(resp.portfolio.rebalance_events[0].date, "2024-01-22");
    assert!(matches!(
        resp.portfolio.rebalance_events[0].triggers.as_slice(),
        [crate::portfolio::RebalanceTrigger::DriftBand { ticker, .. }] if ticker == "AAA"
    ));
}

#[test]
fn trend_following_trades_record_signal_rebalances_and_cash_weights_without_counting_dca_days() {
    use crate::models::{DailyBar, TrendRebalanceFreq};
    use crate::portfolio::{AllocationTarget, PortfolioSlice, RebalanceTrigger};
    use crate::strategy::{CashFlowDirection, DcaFrequency, Strategy};
    use chrono::Datelike;

    // Build 30 trading days (~6 weeks):
    // - Days 0..14: AAA steadily rises (in uptrend -> 100% AAA, 0% CASH)
    // - Days 15..29: AAA drops sharply below both 3d and 6d moving averages (risk-off -> 0% AAA, 100% CASH)
    // Attach TrendFollowing (weekly) + RiskParity (weekly) + Weekly +$100 DCA.
    let start = NaiveDate::from_ymd_opt(2024, 1, 2).expect("valid date");
    let mut aaa_bars = Vec::new();
    let mut bbb_bars = Vec::new();
    let mut cur = start;
    let mut day_idx = 0usize;
    while day_idx < 30 {
        if cur.weekday() != chrono::Weekday::Sat && cur.weekday() != chrono::Weekday::Sun {
            let date_str = cur.format("%Y-%m-%d").to_string();
            let aaa_price = if day_idx < 15 {
                100.0 + day_idx as f64 * 2.0
            } else {
                128.0 - (day_idx - 14) as f64 * 5.0
            };
            // BBB rises mildly with lower vol so RiskParity adjusts weights while AAA flips risk-off
            let bbb_price = 100.0 + day_idx as f64 * 0.5;
            aaa_bars.push(DailyBar {
                date: date_str.clone(),
                close: aaa_price,
                adj_close: aaa_price,
            });
            bbb_bars.push(DailyBar {
                date: date_str,
                close: bbb_price,
                adj_close: bbb_price,
            });
            day_idx += 1;
        }
        cur += chrono::Duration::days(1);
    }

    let bars = HashMap::from([
        ("AAA".to_string(), aaa_bars.clone()),
        ("BBB".to_string(), bbb_bars.clone()),
    ]);

    let trend_spec = Strategy::TrendFollowing {
        name: "Dual Trend 3/6".to_string(),
        fast_lookback_days: 3,
        slow_lookback_days: 6,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };
    let rp_spec = Strategy::RiskParity {
        name: "Risk Parity 5d".to_string(),
        vol_lookback_days: 5,
        check_frequency: TrendRebalanceFreq::Weekly,
    };
    let dca_spec = Strategy::Dca {
        name: "Weekly +$100 DCA".to_string(),
        direction: CashFlowDirection::Contribute,
        amount: 100.0,
        frequency: DcaFrequency::Weekly,
    };

    // Run WITHOUT DCA first
    let req_no_dca = BacktestRequest {
        portfolio: Portfolio {
            name: "Trend Test".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "AAA".to_string(),
                    },
                    weight: 50.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "BBB".to_string(),
                    },
                    weight: 50.0,
                },
            ],
            strategies: vec![rp_spec.clone(), trend_spec.clone()],
        },
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec_no_dca = validate_portfolio_request(&req_no_dca).expect("valid");
    let resp_no_dca = run_portfolio_backtest(
        &req_no_dca,
        spec_no_dca,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    assert!(
        resp_no_dca.portfolio.rebalance_count > 0,
        "trend/risk-parity trades must be counted as rebalances"
    );
    // At least one rebalance event must carry BOTH RiskParity and TrendFollowing signal triggers
    // and reflect the shift into CASH when AAA flips risk-off
    let trend_event = resp_no_dca
        .portfolio
        .rebalance_events
        .iter()
        .find(|ev| {
            ev.triggers.contains(&RebalanceTrigger::Signal {
                strategy: "Dual Trend 3/6".to_string(),
            })
        })
        .expect("expected a Dual Trend 3/6 signal trigger in rebalance_events");
    assert!(
        trend_event
            .weights_after
            .get("CASH")
            .copied()
            .unwrap_or(0.0)
            > 1.0,
        "risk-off trend trade should expose CASH weight in weights_after: {:?}",
        trend_event.weights_after
    );
    assert!(
        trend_event.triggers.contains(&RebalanceTrigger::Signal {
            strategy: "Risk Parity 5d".to_string(),
        }),
        "multi-strategy rebalance day should retain both Risk Parity and Trend triggers: {:?}",
        trend_event.triggers
    );

    // Now run with Trend Following + Weekly DCA (no Risk Parity, flat uptrend except one dip)
    // Verify DCA-only weeks do NOT count as rebalances and DCA never appears as a trigger
    let req_trend_plus_dca = BacktestRequest {
        portfolio: Portfolio {
            name: "Trend + DCA".to_string(),
            slices: vec![
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "AAA".to_string(),
                    },
                    weight: 50.0,
                },
                PortfolioSlice {
                    target: AllocationTarget::Ticker {
                        symbol: "BBB".to_string(),
                    },
                    weight: 50.0,
                },
            ],
            strategies: vec![trend_spec, dca_spec],
        },
        ..req_no_dca
    };
    let spec_trend_dca = validate_portfolio_request(&req_trend_plus_dca).expect("valid");
    let resp_trend_dca = run_portfolio_backtest(
        &req_trend_plus_dca,
        spec_trend_dca,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    let dca_summary = resp_trend_dca.dca_summary.expect("dca_summary present");
    assert!(
        dca_summary.total_contributed >= 400.0,
        "expected multiple weekly DCA contributions, got {}",
        dca_summary.total_contributed
    );
    // Trend only flips once (when AAA drops below its fast/slow SMAs); DCA-only weeks must NOT add events
    assert_eq!(
        resp_trend_dca.portfolio.rebalance_count, 1,
        "expected only the 1 trend regime-flip rebalance (excluding DCA-only weeks), got {}",
        resp_trend_dca.portfolio.rebalance_count
    );
    assert!(
        resp_trend_dca.portfolio.rebalance_events[0]
            .triggers
            .iter()
            .all(|t| matches!(t, RebalanceTrigger::Signal { strategy } if strategy == "Dual Trend 3/6")),
        "DCA must never appear in rebalance triggers: {:?}",
        resp_trend_dca.portfolio.rebalance_events[0].triggers
    );
}

#[test]
fn realizes_short_and_long_term_gains_with_fifo_and_hifo_across_rebalances() {
    // Day 0 (2022-01-03): 50/50 AAA ($100) / BBB ($100) -> 50 sh AAA, 50 sh BBB
    // Day 1 (2022-06-01, 149d): AAA rises to $150 -> AAA weight = 60% (+10% drift -> rebalance #1)
    //   Sells 8.3333 sh AAA at $150 (basis $100, held 149d <= 365d) -> +$416.67 Short-Term gain!
    // Day 2 (2024-01-10, >365d): AAA rises to $240 -> AAA weight = 61.54% (+11.54% drift -> rebalance #2)
    //   Sells AAA at $240 (basis $100, held >365d) -> Long-Term gain!
    let bars = HashMap::from([
        (
            "AAA".to_string(),
            make_bars(&[
                ("2022-01-03", 100.0),
                ("2022-06-01", 150.0),
                ("2024-01-10", 240.0),
            ]),
        ),
        (
            "BBB".to_string(),
            make_bars(&[
                ("2022-01-03", 100.0),
                ("2022-06-01", 100.0),
                ("2024-01-10", 100.0),
            ]),
        ),
    ]);

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    assert_eq!(resp.portfolio.rebalance_events.len(), 2);
    assert_eq!(resp.portfolio.realized_gains.len(), 2);

    // Event 1 (149 days): pure short-term gain (~$416.67)
    let ev1 = resp.portfolio.rebalance_events[0]
        .realized_gains
        .expect("ev1 realized gains");
    assert!((ev1.fifo.short_term - 416.666_666_7).abs() < 1e-2);
    assert!(ev1.fifo.long_term.abs() < 1e-6);

    // Event 2 (>365 days): pure long-term gain
    let ev2 = resp.portfolio.rebalance_events[1]
        .realized_gains
        .expect("ev2 realized gains");
    assert!(ev2.fifo.short_term.abs() < 1e-6);
    assert!(ev2.fifo.long_term > 1_000.0);
}

#[test]
fn tax_drag_deducts_annual_taxes_on_april_15_and_reduces_compounding_equity_and_twr() {
    // 50/50 AAA / BBB with ±5% drift band:
    // - 2022-01-03: $5,000 AAA ($100), $5,000 BBB ($100)
    // - 2022-06-01: AAA jumps to $150 -> rebalance sells 8.3333 sh AAA -> +$416.67 ST gain
    // - 2023-04-17 (first trading day >= Apr 15, 2023): pays 32% ST tax = $133.33 by selling
    //   shares pro-rata (which itself realizes a long-term gain on AAA held > 365 days!)
    // - 2024-04-15: pays 15% LT tax on the gain realized during the 2023-04-17 tax liquidation!
    let bars = HashMap::from([
        (
            "AAA".to_string(),
            make_bars(&[
                ("2022-01-03", 100.0),
                ("2022-06-01", 150.0),
                ("2023-04-14", 150.0),
                ("2023-04-17", 150.0),
                ("2024-04-15", 150.0),
                ("2024-04-16", 150.0),
            ]),
        ),
        (
            "BBB".to_string(),
            make_bars(&[
                ("2022-01-03", 100.0),
                ("2022-06-01", 100.0),
                ("2023-04-14", 100.0),
                ("2023-04-17", 100.0),
                ("2024-04-15", 100.0),
                ("2024-04-16", 100.0),
            ]),
        ),
    ]);

    let pre_tax_req = BacktestRequest {
        portfolio: flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let pre_spec = validate_portfolio_request(&pre_tax_req).expect("valid pre-tax");
    let pre_resp = run_portfolio_backtest(
        &pre_tax_req,
        pre_spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("pre-tax run");

    let mut after_tax_portfolio = flat_portfolio(&[("AAA", 50.0), ("BBB", 50.0)], Some(5.0));
    after_tax_portfolio
        .strategies
        .push(crate::strategy::Strategy::TaxDrag {
            name: "Tax Drag (FIFO 32/15/15%)".to_string(),
            lot_method: crate::tax::LotMethod::Fifo,
            short_term_rate_pct: 32.0,
            long_term_rate_pct: 15.0,
            dividend_rate_pct: 15.0,
        });
    let after_tax_req = BacktestRequest {
        portfolio: after_tax_portfolio,
        ..pre_tax_req
    };
    let after_spec = validate_portfolio_request(&after_tax_req).expect("valid after-tax");
    let after_resp = run_portfolio_backtest(
        &after_tax_req,
        after_spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars),
    )
    .expect("after-tax run");

    // Pre-tax has no tax drag summary; after-tax has 2 annual payments (2023-04-17 + 2024-04-15)
    assert!(pre_resp.portfolio.tax_drag_summary.is_none());
    let summary = after_resp
        .portfolio
        .tax_drag_summary
        .as_ref()
        .expect("tax drag summary");
    let expected_2022_st_tax = (416.666_666_666_7) * 0.32;
    assert!((summary.short_term_tax_paid - expected_2022_st_tax).abs() < 0.05);
    assert!(
        summary.long_term_tax_paid > 0.0,
        "selling appreciated AAA on 2023-04-17 to pay 2022 tax should incur LT tax on 2024-04-15"
    );
    assert_eq!(summary.tax_payments, 2);

    // Equity AND TWR (final_value, total_return, cagr) drop by total_tax_paid (not treated as DCA)
    assert!(after_resp.dca_summary.is_none());
    let pre_final = pre_resp.portfolio.metrics.final_value;
    let after_final = after_resp.portfolio.metrics.final_value;
    assert!((pre_final - after_final - summary.total_tax_paid).abs() < 0.05);
    assert!(after_resp.portfolio.metrics.cagr < pre_resp.portfolio.metrics.cagr);

    // April 15 tax payments are logged in rebalance_events with the TaxDrag strategy trigger
    assert!(
        after_resp
            .portfolio
            .rebalance_events
            .iter()
            .any(|ev| ev.date == "2023-04-17"
                && ev.triggers.iter().any(|t| matches!(
                    t,
                    crate::portfolio::RebalanceTrigger::Signal { strategy }
                        if strategy == "Tax Drag (FIFO 32/15/15%)"
                )))
    );
}

#[test]
fn tax_drag_taxes_cash_dividends_on_april_15_even_without_rebalances() {
    // Pure buy-and-hold dividend ETF: $10,000 initial, 10% dividend on 2023-06-01 -> $1,000 cash div
    // (close stays $100, adj_close steps up so y = 0.10 -> cash_div = $1000 * 0.10/0.90 or
    // choose adj_close ratios so ex-div cash dividend is cleanly measurable).
    let div_bars = vec![
        DailyBar {
            date: "2023-01-03".to_string(),
            close: 100.0,
            adj_close: 90.0,
        },
        DailyBar {
            date: "2023-06-01".to_string(),
            close: 90.0,
            adj_close: 90.0, // m jumps from 0.90 to 1.00 -> y = 1 - 0.90/1.00 = 0.10 ($10/sh div!)
        },
        DailyBar {
            date: "2024-04-15".to_string(),
            close: 90.0,
            adj_close: 90.0,
        },
    ];
    let mut portfolio = flat_portfolio(&[("DIV", 100.0)], None);
    portfolio
        .strategies
        .push(crate::strategy::Strategy::TaxDrag {
            name: "Tax Drag (FIFO 32/15/15%)".to_string(),
            lot_method: crate::tax::LotMethod::Fifo,
            short_term_rate_pct: 32.0,
            long_term_rate_pct: 15.0,
            dividend_rate_pct: 20.0,
        });
    let req = BacktestRequest {
        portfolio,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(HashMap::from([("DIV".to_string(), div_bars)])),
    )
    .expect("run");

    let summary = resp
        .portfolio
        .tax_drag_summary
        .as_ref()
        .expect("tax drag summary");
    // Day 0: 100 sh at val price $100 (or equivalent). On 2023-06-01, ex-div 10% -> $1,000 div.
    // 20% dividend tax = $200 paid on 2024-04-15 -> final equity = $9,800.
    assert!((summary.dividend_tax_paid - 200.0).abs() < 0.05);
    assert!((summary.total_tax_paid - 200.0).abs() < 0.05);
    assert!((resp.portfolio.metrics.final_value - 9_800.0).abs() < 0.05);
}

#[test]
fn tax_drag_rejects_nested_sub_portfolio_or_duplicate_tax_drag_strategies() {
    let tax_strat = crate::strategy::Strategy::TaxDrag {
        name: "Tax Drag".to_string(),
        lot_method: crate::tax::LotMethod::Fifo,
        short_term_rate_pct: 32.0,
        long_term_rate_pct: 15.0,
        dividend_rate_pct: 15.0,
    };

    // Duplicate on root -> rejected
    let mut dup_root = flat_portfolio(&[("SPY", 100.0)], None);
    dup_root.strategies.push(tax_strat.clone());
    dup_root.strategies.push(tax_strat.clone());
    let dup_req = BacktestRequest {
        portfolio: dup_root,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(validate_portfolio_request(&dup_req).is_err());

    // Attached to nested sub-portfolio -> rejected
    let mut child = flat_portfolio(&[("SPY", 100.0)], None);
    child.strategies.push(tax_strat);
    let parent = Portfolio {
        name: "Parent".to_string(),
        slices: vec![crate::portfolio::PortfolioSlice {
            target: crate::portfolio::AllocationTarget::Portfolio {
                portfolio: Box::new(child),
            },
            weight: 100.0,
        }],
        strategies: Vec::new(),
    };
    let nested_req = BacktestRequest {
        portfolio: parent,
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(validate_portfolio_request(&nested_req).is_err());
}

#[test]
fn include_benchmarks_false_omits_benchmarks_and_pre_portfolio_rows() {
    let bars = HashMap::from([
        (
            "SPY".to_string(),
            make_bars(&[
                ("2020-01-02", 100.0),
                ("2021-01-04", 120.0),
                ("2024-01-02", 150.0),
                ("2024-01-03", 155.0),
            ]),
        ),
        (
            "YOUNG".to_string(),
            make_bars(&[("2024-01-02", 10.0), ("2024-01-03", 11.0)]),
        ),
    ]);

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("YOUNG", 100.0)], None),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("run");

    assert!(resp.benchmarks.is_empty());
    assert!(resp.benchmark_series.is_empty());
    assert_eq!(resp.series.len(), 2);
    assert_eq!(resp.series[0].date, "2024-01-02");
    assert!((resp.portfolio.metrics.final_value - 11_000.0).abs() < 1e-6);
}

#[test]
fn risk_free_rate_enum_round_trips_json_and_validates_fixed_bounds() {
    let hist: RiskFreeRate = serde_json::from_str(r#"{"kind":"historical"}"#).expect("hist");
    assert_eq!(hist, RiskFreeRate::Historical);
    assert!(hist.is_historical());

    let fixed: RiskFreeRate =
        serde_json::from_str(r#"{"kind":"fixed","rate_pct":4.5}"#).expect("fixed");
    assert_eq!(fixed, RiskFreeRate::Fixed { rate_pct: 4.5 });
    assert!(!fixed.is_historical());

    let out_of_bounds = BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 100.0)], None),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 55.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    assert!(matches!(
        validate_portfolio_request(&out_of_bounds),
        Err(BacktestError::Validation(_))
    ));
}

#[test]
fn dividend_yield_derived_from_adj_close_vs_close_weights_by_holdings_and_emits_sparse_series() {
    // Build a 1-year series where DIV pays four 1% quarterly distributions (encoded via
    // Yahoo-style backward adj_close ratio m_t = adj_close / close) while GOLD pays none.
    // Because close stays 100.0 and adj_close steps up its ratio on each ex-div date:
    // m_t goes: 0.99^4 -> 0.99^3 -> 0.99^2 -> 0.99 -> 1.00.
    let r = 0.99_f64;
    let div_bars = vec![
        DailyBar {
            date: "2024-01-02".into(),
            close: 100.0,
            adj_close: 100.0 * r.powi(4),
        },
        DailyBar {
            date: "2024-03-15".into(),
            close: 100.0,
            adj_close: 100.0 * r.powi(3),
        },
        DailyBar {
            date: "2024-06-15".into(),
            close: 100.0,
            adj_close: 100.0 * r.powi(2),
        },
        DailyBar {
            date: "2024-09-15".into(),
            close: 100.0,
            adj_close: 100.0 * r,
        },
        DailyBar {
            date: "2024-12-15".into(),
            close: 100.0,
            adj_close: 100.0,
        },
        DailyBar {
            date: "2025-01-02".into(),
            close: 100.0,
            adj_close: 100.0,
        },
    ];
    let gold_bars: Vec<DailyBar> = div_bars
        .iter()
        .map(|b| DailyBar {
            date: b.date.clone(),
            close: 100.0,
            adj_close: 100.0,
        })
        .collect();

    let bars = HashMap::from([
        ("DIV".to_string(), div_bars.clone()),
        ("GOLD".to_string(), gold_bars),
        ("SPY".to_string(), div_bars),
    ]);

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("DIV", 50.0), ("GOLD", 50.0)], Some(0.5)),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid");
    let resp = run_portfolio_backtest(
        &req,
        spec,
        RiskFreeSchedule::Constant(0.0),
        &MarketData::from_bars(bars.clone()),
    )
    .expect("backtest");

    // 50% weight in a ~4%/yr yielding ETF -> ~2.0%/yr portfolio dividend yield.
    assert!(
        (resp.portfolio.metrics.dividend_yield - 0.02).abs() < 0.001,
        "expected ~2.0% portfolio dividend yield, got {:.4}",
        resp.portfolio.metrics.dividend_yield
    );
    // Sparse daily div_yield should only appear on the 4 ex-dividend dates.
    let non_empty_div_days: Vec<&str> = resp
        .series
        .iter()
        .filter(|pt| pt.div_yield.is_some())
        .map(|pt| pt.date.as_str())
        .collect();
    assert_eq!(
        non_empty_div_days,
        vec!["2024-03-15", "2024-06-15", "2024-09-15", "2024-12-15"]
    );

    // Benchmark SPY (100% DIV series) yields ~4.0%/yr and emits sparse benchmark_divs.
    let spy_bench = resp
        .benchmarks
        .iter()
        .find(|b| b.ticker == "SPY")
        .expect("SPY benchmark");
    assert!(
        (spy_bench.metrics.dividend_yield - 0.04).abs() < 0.001,
        "expected ~4.0% SPY dividend yield, got {:.4}",
        spy_bench.metrics.dividend_yield
    );
    let spy_div_days: Vec<&str> = resp
        .benchmark_series
        .iter()
        .filter(|pt| pt.benchmark_divs.contains_key("SPY"))
        .map(|pt| pt.date.as_str())
        .collect();
    assert_eq!(
        spy_div_days,
        vec!["2024-03-15", "2024-06-15", "2024-09-15", "2024-12-15"]
    );
}

#[test]
fn extract_daily_dividend_yields_ignores_rounding_dips_and_non_dividend_series() {
    let bars = [
        DailyBar {
            date: "2024-01-02".into(),
            close: 100.0,
            adj_close: 95.0,
        },
        // Tiny downward rounding dip followed by recovery should produce zero dividend.
        DailyBar {
            date: "2024-01-03".into(),
            close: 100.0,
            adj_close: 94.999,
        },
        DailyBar {
            date: "2024-01-04".into(),
            close: 100.0,
            adj_close: 95.0,
        },
        // Genuine 2% ex-dividend distribution (m jumps from 0.95 to 0.95 / 0.98).
        DailyBar {
            date: "2024-01-05".into(),
            close: 100.0,
            adj_close: 95.0 / 0.98,
        },
    ];

    let yields = extract_daily_dividend_yields(bars.iter());
    assert_eq!(yields.len(), 1);
    assert!((yields["2024-01-05"] - 0.02).abs() < 1e-9);

    let no_div = make_bars(&[("2024-01-02", 100.0), ("2024-06-03", 120.0)]);
    assert!(extract_daily_dividend_yields(no_div.iter()).is_empty());
}

#[test]
fn emits_strategy_telemetry_for_trend_and_vol_target_and_omits_it_for_drift_only() {
    use crate::models::TrendRebalanceFreq;
    use crate::portfolio::{AllocationTarget, PortfolioSlice};
    use crate::strategy::Strategy;
    use chrono::{Datelike, Weekday};

    // 40 days: rising uptrend (days 0..20) then sharp crash (days 20..40) so dual trend flips 1.0 -> 0.5 -> 0.0
    let mut day = NaiveDate::from_ymd_opt(2024, 1, 2).expect("valid start");
    let mut bars = Vec::with_capacity(40);
    let mut price = 100.0;
    for i in 0..40 {
        if i < 20 {
            price *= if i % 2 == 0 { 1.02 } else { 1.01 };
        } else {
            price *= if i % 2 == 0 { 0.95 } else { 0.97 };
        }
        bars.push(DailyBar {
            date: day.format("%Y-%m-%d").to_string(),
            close: price,
            adj_close: price,
        });
        day = day.succ_opt().expect("next day");
        while matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            day = day.succ_opt().expect("next weekday");
        }
    }
    let start_date = bars[12].date.clone();
    let end_date = bars.last().expect("last bar").date.clone();
    let mut bars_by_ticker = HashMap::new();
    bars_by_ticker.insert("AAA".to_string(), bars);
    let md = MarketData::from_bars(bars_by_ticker);

    // 1. TrendFollowing + VolatilityTargeting portfolio emits telemetry spanning start..=end
    let trend_req = BacktestRequest {
        portfolio: Portfolio {
            name: "Trend+VT".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "AAA".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![
                Strategy::TrendFollowing {
                    name: "Trend 3/8d Daily".to_string(),
                    fast_lookback_days: 3,
                    slow_lookback_days: 8,
                    check_frequency: TrendRebalanceFreq::Daily,
                    cash_ticker: None,
                },
                Strategy::VolatilityTargeting {
                    name: "Vol Target 40% 5d Daily".to_string(),
                    target_vol_pct: 40.0,
                    vol_lookback_days: 5,
                    target_mode: crate::strategy::VolTargetMode::BreadthScaled,
                    check_frequency: TrendRebalanceFreq::Daily,
                },
                Strategy::Leverage {
                    name: "Max Leverage 2x".to_string(),
                    mode: crate::strategy::LeverageMode::MaxLeverage { max_leverage: 2.0 },
                    borrow_rate: crate::strategy::BorrowRate::default(),
                },
            ],
        },
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: Some(start_date.clone()),
        end_date: Some(end_date.clone()),
        price_feeds: std::collections::BTreeMap::new(),
    };
    let trend_spec = validate_portfolio_request(&trend_req).expect("valid trend+vt spec");
    let resp = run_portfolio_backtest(
        &trend_req,
        trend_spec,
        RiskFreeSchedule::from_rate(RiskFreeRate::Fixed { rate_pct: 0.0 }, None),
        &md,
    )
    .expect("trend+vt backtest");
    let telem = &resp.portfolio.strategy_telemetry;
    assert!(
        !telem.is_empty(),
        "expected strategy_telemetry to be populated"
    );
    assert_eq!(telem.first().expect("first").date, start_date);
    assert_eq!(telem.last().expect("last").date, end_date);
    // Must capture full (1.0), half (0.5), and cash (0.0) trend exposures as well as levered exposure (>100%)
    assert!(
        telem.iter().any(|p| (p.trend_exposure - 1.0).abs() < 1e-6),
        "expected full (1.0) trend exposure in telemetry"
    );
    assert!(
        telem.iter().any(|p| (p.trend_exposure - 0.5).abs() < 1e-6),
        "expected half (0.5) trend exposure in telemetry"
    );
    assert!(
        telem.iter().any(|p| p.trend_exposure < 1e-6),
        "expected cash (0.0) trend exposure in telemetry"
    );
    assert!(
        telem.iter().any(|p| p.gross_exposure_pct > 105.0),
        "expected >100% levered gross exposure in telemetry"
    );
    assert!(
        telem
            .iter()
            .all(|p| p.ticker_trend_exposure.contains_key("AAA")),
        "expected per-ticker trend exposure for AAA"
    );

    // 2. Drift-band-only portfolio omits strategy_telemetry (zero overhead)
    let drift_req = BacktestRequest {
        portfolio: Portfolio {
            name: "Drift Only".to_string(),
            slices: vec![PortfolioSlice {
                target: AllocationTarget::Ticker {
                    symbol: "AAA".to_string(),
                },
                weight: 100.0,
            }],
            strategies: vec![Strategy::DriftBandRebalance {
                name: "Drift Band ±3%".to_string(),
                threshold_pct: 3.0,
            }],
        },
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 0.0 },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: Some(start_date),
        end_date: Some(end_date),
        price_feeds: std::collections::BTreeMap::new(),
    };
    let drift_spec = validate_portfolio_request(&drift_req).expect("valid drift spec");
    let drift_resp = run_portfolio_backtest(
        &drift_req,
        drift_spec,
        RiskFreeSchedule::from_rate(RiskFreeRate::Fixed { rate_pct: 0.0 }, None),
        &md,
    )
    .expect("drift backtest");
    assert!(drift_resp.portfolio.strategy_telemetry.is_empty());
    assert_eq!(
        drift_resp.portfolio.strategy_metadata,
        vec![crate::models::StrategyMeta {
            name: "Drift Band ±3%".to_string(),
            kind: crate::strategy::StrategyKind::DriftBandRebalance,
        }]
    );
}

#[test]
fn compact_strategy_telemetry_enforces_hard_cap_even_with_daily_trend_flips() {
    let points: Vec<StrategyTelemetryPoint> = (0..2500)
        .map(|i| StrategyTelemetryPoint {
            date: format!("2020-{:02}-{:02}", (i / 28) % 12 + 1, (i % 28) + 1),
            gross_exposure_pct: if i % 2 == 0 { 100.0 } else { 0.0 },
            trend_exposure: if i % 2 == 0 { 1.0 } else { 0.0 },
            ticker_trend_exposure: BTreeMap::from([(
                "AAA".to_string(),
                if i % 2 == 0 { 1.0 } else { 0.0 },
            )]),
            weights: BTreeMap::from([("AAA".to_string(), 100.0)]),
        })
        .collect();

    let first_date = points.first().expect("first").date.clone();
    let last_date = points.last().expect("last").date.clone();
    let compacted = compact_strategy_telemetry(points, MAX_TELEMETRY_POINTS);
    assert!(compacted.len() <= MAX_TELEMETRY_POINTS);
    assert_eq!(compacted.first().expect("first").date, first_date);
    assert_eq!(compacted.last().expect("last").date, last_date);
}

#[test]
fn compute_metrics_handles_zero_equity_wipeout_and_short_window_without_nan_or_inf() {
    // 1. Margin wipeout: value drops to 0.0 and stays at 0.0 (previously 0.0 / 0.0 = NaN)
    let dates = vec![
        "2024-01-02".to_string(),
        "2024-01-03".to_string(),
        "2024-01-04".to_string(),
    ];
    let values = vec![10_000.0, 0.0, 0.0];
    let rf = vec![0.0, 0.0, 0.0];
    let wiped = compute_metrics_with_rf(&dates, &values, &rf).expect("finite wiped metrics");
    assert!(wiped.metrics.cagr.is_finite());
    assert!(wiped.metrics.annualized_volatility.is_finite());
    assert!(wiped.metrics.sharpe_ratio.is_finite());

    // 2. Short 2-day window with extreme jump (previously (10.0).powf(365.25) = +inf)
    let short_dates = vec!["2024-01-02".to_string(), "2024-01-03".to_string()];
    let jump_vals = vec![10_000.0, 100_000.0];
    let jumped = compute_metrics_with_rf(&short_dates, &jump_vals, &[0.0, 0.0])
        .expect("finite jump metrics");
    assert!(jumped.metrics.cagr.is_finite());
    assert!(jumped.metrics.sharpe_ratio.is_finite());
}

#[test]
fn run_portfolio_backtest_with_empty_catalog_omits_benchmarks_and_static_expense_ratios() {
    let mut map = HashMap::new();
    map.insert(
        "SPY".to_string(),
        make_bars(&[
            ("2024-01-02", 100.0),
            ("2024-01-03", 101.0),
            ("2024-01-04", 102.0),
        ]),
    );
    map.insert(
        "VT".to_string(),
        make_bars(&[
            ("2024-01-02", 100.0),
            ("2024-01-03", 100.5),
            ("2024-01-04", 101.0),
        ]),
    );
    let md = MarketData::from_bars(map);

    let req = BacktestRequest {
        portfolio: flat_portfolio(&[("SPY", 100.0)], None),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Fixed { rate_pct: 4.0 },
        align_to_benchmarks: true,
        include_benchmarks: true,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let spec = validate_portfolio_request(&req).expect("valid req");
    let rf = RiskFreeSchedule::from_rate(req.risk_free_rate, None);
    let empty_catalog = AssetCatalog::empty();

    let resp = run_portfolio_backtest_with_catalog(&req, spec, rf, &md, &empty_catalog)
        .expect("backtest succeeds with empty catalog");
    assert!(resp.benchmarks.is_empty());
    assert_eq!(resp.portfolio.expense_ratio_pct, None);
}
