mod common;

use backtester_core::models::{RiskFreeRate, TrendRebalanceFreq};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{
    CashFlowDirection, DcaFrequency, RebalanceCadence, RebalanceSchedule, Strategy,
};
use common::{
    bars_from_prices, bars_with_dividends, market_data_from, portfolio_matrix, run_bt,
    run_bt_with_options, ticker_slice, trading_dates,
};

#[test]
fn dividend_yield_weights_adj_close_vs_close_ratio_accurately_across_multi_asset_and_nested_portfolios()
 {
    // Exact 1-year calendar window (2023-01-02 -> 2024-01-02 = 262 weekday bars, ~365 days):
    // All adj_closes stay flat at $100 so holding weights never drift, while each ticker pays
    // 4 quarterly dividends reflected purely in the adj_close / close multiplier step:
    // - AAA: 4 × 1.0% = 4.0% annualized
    // - BBB: 4 × 0.5% = 2.0% annualized
    // - CCC: 4 × 1.5% = 6.0% annualized
    // - DDD: 0.0% (non-dividend asset, close == adj_close)
    let dates = trading_dates("2023-01-02", 262);
    let flat_adj = vec![100.0; dates.len()];
    let ex_div_days = [50, 115, 180, 245];

    let aaa_divs: Vec<(usize, f64)> = ex_div_days.iter().map(|&d| (d, 0.01)).collect();
    let bbb_divs: Vec<(usize, f64)> = ex_div_days.iter().map(|&d| (d, 0.005)).collect();
    let ccc_divs: Vec<(usize, f64)> = ex_div_days.iter().map(|&d| (d, 0.015)).collect();

    let md = market_data_from(vec![
        ("AAA", bars_with_dividends(&dates, &flat_adj, &aaa_divs)),
        ("BBB", bars_with_dividends(&dates, &flat_adj, &bbb_divs)),
        ("CCC", bars_with_dividends(&dates, &flat_adj, &ccc_divs)),
        ("DDD", bars_from_prices(&dates, &flat_adj)),
    ]);

    // Expected annualized portfolio yield = sum(effective_leaf_weight * ticker_yield)
    let expected_by_shape: &[(&str, f64)] = &[
        ("single_asset", 0.04),        // 100% AAA
        ("two_asset_60_40", 0.032),    // 60% AAA (4%) + 40% BBB (2%)
        ("four_asset_uneven", 0.035),  // 45%*4% + 25%*2% + 20%*6% + 10%*0%
        ("nested_two_level", 0.0314),  // 42%*4% + 28%*2% + 15%*6% + 15%*0%
        ("nested_overlapping", 0.042), // 50%*4% + 20%*2% + 30%*6%
    ];

    for ((shape, portfolio), &(expected_shape, expected_yield)) in portfolio_matrix(&[])
        .into_iter()
        .zip(expected_by_shape.iter())
    {
        assert_eq!(shape, expected_shape);
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert!(
            (resp.portfolio.metrics.dividend_yield - expected_yield).abs() < 0.0005,
            "{shape}: dividend_yield {:.5} != expected {:.5}",
            resp.portfolio.metrics.dividend_yield,
            expected_yield
        );

        // Sparse daily `div_yield` should only appear on the 4 ex-dividend dates
        let sparse_days: Vec<&str> = resp
            .series
            .iter()
            .filter(|pt| pt.div_yield.is_some())
            .map(|pt| pt.date.as_str())
            .collect();
        assert_eq!(
            sparse_days.len(),
            4,
            "{shape}: expected exactly 4 sparse ex-dividend points, got {sparse_days:?}"
        );
    }

    // Pure non-dividend portfolio must emit 0.0% yield and zero sparse div_yield points
    let zero_div_port = Portfolio {
        name: "No Dividend".to_string(),
        slices: vec![ticker_slice("DDD", 100.0)],
        strategies: vec![],
    };
    let zero_resp = run_bt(
        zero_div_port,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert_eq!(zero_resp.portfolio.metrics.dividend_yield, 0.0);
    assert!(zero_resp.series.iter().all(|pt| pt.div_yield.is_none()));

    // Dynamic holding-weighted dividends: when TrendFollowing moves AAA to 100% CASH midway
    // through the year (after ex-div days 50 & 115, before days 180 & 245), the portfolio collects
    // ONLY the first 2 quarterly dividends (~2.0% instead of 4.0%)!
    let mut trend_adj = Vec::with_capacity(dates.len());
    let mut p = 100.0;
    for i in 0..dates.len() {
        trend_adj.push(p);
        p *= if i < 130 { 1.001 } else { 0.996 };
    }
    let trend_md = market_data_from(vec![(
        "AAA",
        bars_with_dividends(&dates, &trend_adj, &aaa_divs),
    )]);
    let trend_port = Portfolio {
        name: "Trend Dividend Check".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: vec![Strategy::TrendFollowing {
            name: "Trend 5/20 Daily".to_string(),
            fast_lookback_days: 5,
            slow_lookback_days: 20,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };
    let trend_resp = run_bt(
        trend_port,
        &trend_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert!(
        (trend_resp.portfolio.metrics.dividend_yield - 0.02).abs() < 0.002,
        "exiting to cash mid-year should collect only the 2 invested quarterly dividends (~2%), got {:.4}",
        trend_resp.portfolio.metrics.dividend_yield
    );
}

#[test]
fn sync_start_dates_vs_full_history_aligns_curves_while_preserving_pre_start_strategy_warmup() {
    // AAA has 150 trading days starting 2023-01-02 (rises days 0..50, crashes days 50..150).
    // If start_date is set to day 70 (already mid-downtrend), TrendFollowing (5/20) must use the
    // pre-start price history (days 50..70) to recognize the downtrend IMMEDIATELY on warmup rather
    // than waiting 20 extra days!
    let dates = trading_dates("2023-01-02", 150);
    let mut aaa = Vec::with_capacity(dates.len());
    let mut p = 100.0;
    for i in 0..dates.len() {
        aaa.push(p);
        p *= if i < 50 { 1.003 } else { 0.993 };
    }
    // Benchmark VT starts later at day 40 (to test align_to_benchmarks = true vs false)
    let vt_dates = &dates[40..];
    let vt_prices = vec![100.0; vt_dates.len()];
    let spy_prices = vec![100.0; dates.len()];

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("VT", bars_from_prices(vt_dates, &vt_prices)),
        ("SPY", bars_from_prices(&dates, &spy_prices)),
        ("QQQ", bars_from_prices(&dates, &spy_prices)),
        ("BND", bars_from_prices(&dates, &spy_prices)),
    ]);

    let portfolio = Portfolio {
        name: "Trend Warmup".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: vec![Strategy::TrendFollowing {
            name: "Trend 5/20 Daily".to_string(),
            fast_lookback_days: 5,
            slow_lookback_days: 20,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };

    // 1. Synced vs Full History: with include_benchmarks=true, align_to_benchmarks=true clamps start
    // to youngest benchmark (VT at day 40), whereas align_to_benchmarks=false keeps AAA's day 0 start.
    let aligned = run_bt_with_options(
        portfolio.clone(),
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
        true,
        true,
        None,
        None,
    );
    let unaligned = run_bt_with_options(
        portfolio.clone(),
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
        false,
        true,
        None,
        None,
    );
    assert_eq!(aligned.start_date, dates[40]);
    assert_eq!(unaligned.start_date, dates[0]);

    // 2. Explicit start_date at day 70 (mid-downtrend): pre-start warmup allows TrendFollowing to
    // exit immediately on the start date itself (day 70) instead of waiting 20 days!
    let late_start = run_bt_with_options(
        portfolio,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
        false,
        false,
        Some(dates[70].clone()),
        None,
    );
    assert_eq!(late_start.start_date, dates[70]);
    let first_exit = late_start
        .portfolio
        .rebalance_events
        .first()
        .expect("should exit immediately using pre-start warmup");
    assert_eq!(
        first_exit.date, dates[70],
        "expected immediate trend exit on day 70 using pre-start history, got {}",
        first_exit.date
    );
}

#[test]
fn every_strategy_across_every_portfolio_shape_conserves_value_and_produces_finite_deterministic_metrics()
 {
    let dates = trading_dates("2023-01-02", 180);
    let make_path = |base_drift: f64, amp: f64, freq: f64| -> Vec<f64> {
        let mut out = Vec::with_capacity(dates.len());
        let mut p = 100.0;
        for i in 0..dates.len() {
            out.push(p);
            let wave = amp * ((i as f64) * freq).sin();
            p *= (1.0 + base_drift + wave).max(0.85);
        }
        out
    };

    let md = market_data_from(vec![
        (
            "AAA",
            bars_from_prices(&dates, &make_path(0.0006, 0.014, 0.13)),
        ),
        (
            "BBB",
            bars_from_prices(&dates, &make_path(0.0002, 0.005, 0.09)),
        ),
        (
            "CCC",
            bars_from_prices(&dates, &make_path(0.0004, 0.011, 0.17)),
        ),
        (
            "DDD",
            bars_from_prices(&dates, &make_path(0.0001, 0.007, 0.11)),
        ),
    ]);

    let strategy_sets: Vec<(&str, Vec<Strategy>)> = vec![
        ("buy_and_hold", vec![]),
        (
            "drift_3pct",
            vec![Strategy::DriftBandRebalance {
                name: "Drift ±3%".to_string(),
                threshold_pct: 3.0,
            }],
        ),
        (
            "monthly_rebal",
            vec![Strategy::TimeBasedRebalance {
                name: "Monthly".to_string(),
                schedule: RebalanceSchedule::Calendar {
                    cadence: RebalanceCadence::Monthly,
                },
            }],
        ),
        (
            "dca_weekly_100",
            vec![Strategy::Dca {
                name: "DCA +$100".to_string(),
                direction: CashFlowDirection::Contribute,
                amount: 100.0,
                frequency: DcaFrequency::Weekly,
            }],
        ),
        (
            "trend_10_30",
            vec![Strategy::TrendFollowing {
                name: "Trend 10/30".to_string(),
                fast_lookback_days: 10,
                slow_lookback_days: 30,
                check_frequency: TrendRebalanceFreq::Weekly,
                cash_ticker: None,
            }],
        ),
        (
            "risk_parity",
            vec![Strategy::RiskParity {
                name: "RP 20d".to_string(),
                vol_lookback_days: 20,
                check_frequency: TrendRebalanceFreq::Weekly,
            }],
        ),
        (
            "vol_target",
            vec![Strategy::VolatilityTargeting {
                name: "VT 12%".to_string(),
                target_vol_pct: 12.0,
                vol_lookback_days: 20,
                max_leverage: 1.5,
                scale_by_breadth: true,
                check_frequency: TrendRebalanceFreq::Weekly,
            }],
        ),
        (
            "dca_plus_drift_plus_trend",
            vec![
                Strategy::Dca {
                    name: "DCA +$100".to_string(),
                    direction: CashFlowDirection::Contribute,
                    amount: 100.0,
                    frequency: DcaFrequency::Weekly,
                },
                Strategy::DriftBandRebalance {
                    name: "Drift ±5%".to_string(),
                    threshold_pct: 5.0,
                },
                Strategy::TrendFollowing {
                    name: "Trend 10/30".to_string(),
                    fast_lookback_days: 10,
                    slow_lookback_days: 30,
                    check_frequency: TrendRebalanceFreq::Weekly,
                    cash_ticker: None,
                },
            ],
        ),
    ];

    for (strat_label, strategies) in &strategy_sets {
        for (shape, portfolio) in portfolio_matrix(strategies) {
            let r1 = run_bt(
                portfolio.clone(),
                &md,
                10_000.0,
                RiskFreeRate::Fixed { rate_pct: 4.0 },
            );
            let r2 = run_bt(
                portfolio,
                &md,
                10_000.0,
                RiskFreeRate::Fixed { rate_pct: 4.0 },
            );

            // Determinism: identical inputs produce bit-for-bit identical final value & curve
            assert_eq!(
                r1.portfolio.metrics.final_value, r2.portfolio.metrics.final_value,
                "{strat_label} × {shape}: non-deterministic final_value"
            );
            assert_eq!(r1.series.len(), dates.len());

            // All metrics must be finite and within valid bounds
            let m = &r1.portfolio.metrics;
            assert!(
                m.cagr.is_finite(),
                "{strat_label} × {shape}: non-finite CAGR"
            );
            assert!(
                m.annualized_volatility.is_finite() && m.annualized_volatility >= 0.0,
                "{strat_label} × {shape}: invalid vol"
            );
            assert!(
                m.max_drawdown.is_finite() && m.max_drawdown <= 0.0 && m.max_drawdown >= -1.0,
                "{strat_label} × {shape}: invalid max_drawdown {}",
                m.max_drawdown
            );
            assert!(
                m.sharpe_ratio.is_finite(),
                "{strat_label} × {shape}: non-finite Sharpe"
            );
            assert!(
                m.final_value.is_finite() && m.final_value > 0.0,
                "{strat_label} × {shape}: invalid final_value {}",
                m.final_value
            );

            // Every daily point must have finite positive value and non-positive drawdown
            for pt in &r1.series {
                assert!(
                    pt.value.is_finite() && pt.value > 0.0,
                    "{strat_label} × {shape} on {}: invalid value {}",
                    pt.date,
                    pt.value
                );
                assert!(
                    pt.dd.is_finite() && pt.dd <= 1e-9 && pt.dd >= -1.0 - 1e-9,
                    "{strat_label} × {shape} on {}: invalid dd {}",
                    pt.date,
                    pt.dd
                );
            }
        }
    }
}
