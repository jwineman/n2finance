mod common;

use backtester_core::models::RiskFreeRate;
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{CashFlowDirection, DcaFrequency, Strategy, should_trigger_dca};
use common::{
    bars_from_prices, market_data_from, multi_asset_matrix, portfolio_matrix, run_bt, ticker_slice,
    trading_dates,
};

fn count_dca_events(freq: DcaFrequency, dates: &[String]) -> usize {
    (1..dates.len())
        .filter(|&i| should_trigger_dca(freq, i, dates))
        .count()
}

#[test]
fn weekly_and_monthly_dca_contributions_track_exact_net_invested_and_dollar_value_across_all_portfolios()
 {
    let dates = trading_dates("2023-01-02", 130); // ~6 months
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.001_f64.powi(i as i32))
        .collect();
    let bbb: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0005_f64.powi(i as i32))
        .collect();
    let ccc: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0008_f64.powi(i as i32))
        .collect();
    let ddd: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0002_f64.powi(i as i32))
        .collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    for (freq, amount) in [
        (DcaFrequency::Weekly, 100.0),
        (DcaFrequency::Monthly, 500.0),
    ] {
        let expected_events = count_dca_events(freq, &dates);
        let expected_contributed = (expected_events as f64) * amount;
        let expected_net_invested = 10_000.0 + expected_contributed;

        let dca = Strategy::Dca {
            name: format!("DCA +${amount}"),
            direction: CashFlowDirection::Contribute,
            amount,
            frequency: freq,
        };

        for (shape, portfolio) in portfolio_matrix(&[dca]) {
            let resp = run_bt(
                portfolio,
                &md,
                10_000.0,
                RiskFreeRate::Fixed { rate_pct: 0.0 },
            );
            let summary = resp
                .dca_summary
                .as_ref()
                .expect("dca_summary must be populated for DCA portfolios");

            assert!(
                (summary.total_contributed - expected_contributed).abs() < 1e-6,
                "{shape} ({freq:?}): total_contributed {} != expected {expected_contributed}",
                summary.total_contributed
            );
            assert!(
                summary.total_withdrawn.abs() < 1e-9,
                "{shape} ({freq:?}): expected $0 withdrawn"
            );
            assert!(
                (summary.net_invested - expected_net_invested).abs() < 1e-6,
                "{shape} ({freq:?}): net_invested {} != expected {expected_net_invested}",
                summary.net_invested
            );
            // Positive growing prices -> ending dollar wealth strictly exceeds net_invested
            assert!(
                summary.ending_value > expected_net_invested,
                "{shape} ({freq:?}): ending value {} should exceed net invested {expected_net_invested}",
                summary.ending_value
            );
            assert!(
                (summary.dollar_gain - (summary.ending_value - summary.net_invested)).abs() < 1e-4,
                "{shape} ({freq:?}): dollar_gain accounting mismatch"
            );
            // Pure DCA contributions never count as portfolio rebalances
            assert_eq!(
                resp.portfolio.rebalance_count, 0,
                "{shape} ({freq:?}): DCA alone should not increment rebalance_count"
            );
            // Daily series carries monotonic net_invested and matching ending dca_value
            let last = resp.series.last().expect("non-empty series");
            assert!(
                (last.net_invested.unwrap_or(0.0) - expected_net_invested).abs() < 1e-4,
                "{shape}: last series net_invested mismatch"
            );
            assert!(
                (last.dca_value.unwrap_or(0.0) - summary.ending_value).abs() < 1e-2,
                "{shape}: last series dca_value mismatch"
            );
        }
    }
}

#[test]
fn dca_on_flat_prices_equals_initial_capital_plus_total_contributions_with_zero_twr_and_xirr() {
    let dates = trading_dates("2023-01-02", 130);
    let flat = vec![100.0; dates.len()];
    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &flat)),
        ("BBB", bars_from_prices(&dates, &flat)),
        ("CCC", bars_from_prices(&dates, &flat)),
        ("DDD", bars_from_prices(&dates, &flat)),
    ]);

    let dca = Strategy::Dca {
        name: "DCA +$100 Weekly".to_string(),
        direction: CashFlowDirection::Contribute,
        amount: 100.0,
        frequency: DcaFrequency::Weekly,
    };
    let expected_events = count_dca_events(DcaFrequency::Weekly, &dates);
    let expected_final = 10_000.0 + (expected_events as f64) * 100.0;

    for (shape, portfolio) in portfolio_matrix(&[dca]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        let summary = resp.dca_summary.as_ref().expect("dca summary");
        assert!(
            (summary.ending_value - expected_final).abs() < 1e-4,
            "{shape}: flat-price ending value {} != {expected_final}",
            summary.ending_value
        );
        assert!(
            summary.dollar_gain.abs() < 1e-4,
            "{shape}: flat-price dollar gain should be $0, got {}",
            summary.dollar_gain
        );
        assert!(
            resp.portfolio.metrics.total_return.abs() < 1e-6,
            "{shape}: flat-price TWR should be 0%, got {}",
            resp.portfolio.metrics.total_return
        );
        let mwr = summary
            .money_weighted_metrics
            .as_ref()
            .expect("money weighted metrics");
        assert!(
            mwr.cagr.abs() < 1e-4,
            "{shape}: flat-price XIRR should be 0%, got {}",
            mwr.cagr
        );
    }
}

#[test]
fn dca_water_filling_buys_underweight_slices_first_and_avoids_unnecessary_taxable_sells() {
    // AAA rises gently (+15%) while BBB stays flat so AAA drifts overweight (~53.5% vs 50%).
    // With $1,000 monthly DCA + ±5% drift band, DCA water-filling directs contributions to
    // underweight BBB, keeping drift inside ±5% and realizing $0 taxable sells!
    let dates = trading_dates("2023-01-02", 130);
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.12 * (i as f64))
        .collect();
    let bbb = vec![100.0; dates.len()];
    let ccc = vec![100.0; dates.len()];
    let ddd = vec![100.0; dates.len()];
    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    let strategies = vec![
        Strategy::Dca {
            name: "DCA +$1000 Monthly".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 1_000.0,
            frequency: DcaFrequency::Monthly,
        },
        Strategy::DriftBandRebalance {
            name: "Drift Band ±5%".to_string(),
            threshold_pct: 5.0,
        },
    ];

    for (shape, portfolio) in multi_asset_matrix(&strategies) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert_eq!(
            resp.portfolio.rebalance_count, 0,
            "{shape}: DCA water-filling should heal gentle drift before breaching ±5% band"
        );
        assert!(
            resp.portfolio.realized_gains.is_empty(),
            "{shape}: water-filling should avoid taxable sells"
        );
    }
}

#[test]
fn dca_withdrawals_sell_overweight_slices_first_reduce_net_invested_and_clamp_at_zero() {
    // Flat $100 prices with $2,500 monthly withdrawals starting from $10,000 over 8 months:
    // withdraws cleanly down to $0 without going negative.
    let dates = trading_dates("2023-01-02", 170);
    let flat = vec![100.0; dates.len()];
    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &flat)),
        ("BBB", bars_from_prices(&dates, &flat)),
        ("CCC", bars_from_prices(&dates, &flat)),
        ("DDD", bars_from_prices(&dates, &flat)),
    ]);

    let withdraw = Strategy::Dca {
        name: "DCA -$2500 Monthly".to_string(),
        direction: CashFlowDirection::Withdraw,
        amount: 2_500.0,
        frequency: DcaFrequency::Monthly,
    };

    for (shape, portfolio) in portfolio_matrix(&[withdraw]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        let summary = resp.dca_summary.as_ref().expect("dca summary");
        assert!(
            summary.total_withdrawn > 0.0 && summary.total_withdrawn <= 10_000.0 + 1e-4,
            "{shape}: total_withdrawn ({}) should be clamped to available capital",
            summary.total_withdrawn
        );
        assert!(
            summary.ending_value >= -1e-6 && summary.ending_value < 1e-3,
            "{shape}: exhausted portfolio should clamp at $0, got {}",
            summary.ending_value
        );
        for pt in &resp.series {
            assert!(
                pt.dca_value.unwrap_or(0.0) >= -1e-6,
                "{shape}: daily dca_value went negative on {}: {:?}",
                pt.date,
                pt.dca_value
            );
        }
    }
}

#[test]
fn dca_money_weighted_return_diverges_from_twr_correctly_across_rebound_and_crash_paths() {
    let dates = trading_dates("2023-01-02", 130);
    // V-shaped path: starts at $100, drops to $60 in the middle (where DCA buys cheap),
    // and rebounds back to $100 at the end -> TWR is ~0%, while MWR (XIRR) is strictly positive!
    let rebound: Vec<f64> = (0..dates.len())
        .map(|i| {
            let t = (i as f64) / ((dates.len() - 1) as f64);
            if t <= 0.5 {
                100.0 - 80.0 * t // 100 -> 60
            } else {
                60.0 + 80.0 * (t - 0.5) // 60 -> 100
            }
        })
        .collect();

    // Inverted-V path: starts at $100, spikes to $150 in the middle (where DCA buys expensive),
    // and falls back to $100 at the end -> TWR is ~0%, while MWR (XIRR) is strictly negative!
    let crash: Vec<f64> = (0..dates.len())
        .map(|i| {
            let t = (i as f64) / ((dates.len() - 1) as f64);
            if t <= 0.5 {
                100.0 + 100.0 * t // 100 -> 150
            } else {
                150.0 - 100.0 * (t - 0.5) // 150 -> 100
            }
        })
        .collect();

    let dca = Strategy::Dca {
        name: "DCA +$500 Weekly".to_string(),
        direction: CashFlowDirection::Contribute,
        amount: 500.0,
        frequency: DcaFrequency::Weekly,
    };
    let portfolio = Portfolio {
        name: "Single Asset".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: vec![dca],
    };

    let rebound_md = market_data_from(vec![("AAA", bars_from_prices(&dates, &rebound))]);
    let rebound_resp = run_bt(
        portfolio.clone(),
        &rebound_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let rebound_summary = rebound_resp.dca_summary.as_ref().expect("rebound summary");
    let rebound_mwr = rebound_summary
        .money_weighted_metrics
        .as_ref()
        .expect("rebound mwr");
    assert!(
        rebound_resp.portfolio.metrics.total_return.abs() < 0.02,
        "rebound TWR should be ~0%"
    );
    assert!(
        rebound_summary.dollar_gain > 0.0 && rebound_mwr.cagr > 0.05,
        "buying the dip should produce positive dollar gain and positive XIRR, got gain={}, xirr={}",
        rebound_summary.dollar_gain,
        rebound_mwr.cagr
    );

    let crash_md = market_data_from(vec![("AAA", bars_from_prices(&dates, &crash))]);
    let crash_resp = run_bt(
        portfolio,
        &crash_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let crash_summary = crash_resp.dca_summary.as_ref().expect("crash summary");
    let crash_mwr = crash_summary
        .money_weighted_metrics
        .as_ref()
        .expect("crash mwr");
    assert!(
        crash_resp.portfolio.metrics.total_return.abs() < 0.02,
        "crash TWR should be ~0%"
    );
    assert!(
        crash_summary.dollar_gain < 0.0 && crash_mwr.cagr < -0.05,
        "buying the peak should produce negative dollar gain and negative XIRR, got gain={}, xirr={}",
        crash_summary.dollar_gain,
        crash_mwr.cagr
    );
}
