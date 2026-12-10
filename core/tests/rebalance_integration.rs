mod common;

use backtester_core::models::RiskFreeRate;
use backtester_core::portfolio::{Portfolio, TradeSide};
use backtester_core::strategy::{RebalanceCadence, RebalanceSchedule, Strategy};
use common::{
    bars_from_prices, market_data_from, multi_asset_matrix, portfolio_slice, run_bt, ticker_slice,
    trading_dates,
};

#[test]
fn drift_band_rebalance_holds_inside_band_and_restores_exact_target_weights_on_breach_across_all_portfolios()
 {
    let dates = trading_dates("2023-01-02", 100);

    // 1. Tiny price move (+1% on AAA, flat on others) -> drift stays well inside ±5% band -> 0 rebalances
    let mild_aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.01 * (i as f64))
        .collect();
    let flat = vec![100.0; dates.len()];
    let mild_md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &mild_aaa)),
        ("BBB", bars_from_prices(&dates, &flat)),
        ("CCC", bars_from_prices(&dates, &flat)),
        ("DDD", bars_from_prices(&dates, &flat)),
    ]);

    let drift_5 = Strategy::DriftBandRebalance {
        name: "Drift Band ±5%".to_string(),
        threshold_pct: 5.0,
    };

    for (shape, portfolio) in multi_asset_matrix(std::slice::from_ref(&drift_5)) {
        let resp = run_bt(
            portfolio,
            &mild_md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert_eq!(
            resp.portfolio.rebalance_count, 0,
            "{shape}: tiny move should not breach ±5% drift band"
        );
    }

    // 2. Large divergence (AAA quadruples to $400 while others stay flat) -> breaches ±5% band on
    // every multi-asset shape (including overlapping sleeves) and restores exact target weights.
    let surge_aaa: Vec<f64> = (0..dates.len()).map(|i| 100.0 + 3.0 * (i as f64)).collect();
    let surge_md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &surge_aaa)),
        ("BBB", bars_from_prices(&dates, &flat)),
        ("CCC", bars_from_prices(&dates, &flat)),
        ("DDD", bars_from_prices(&dates, &flat)),
    ]);

    for (shape, portfolio) in multi_asset_matrix(&[drift_5]) {
        let target_map: std::collections::HashMap<String, f64> = portfolio
            .effective_leaf_allocations()
            .into_iter()
            .map(|a| (a.ticker, a.weight))
            .collect();

        let resp = run_bt(
            portfolio,
            &surge_md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert!(
            resp.portfolio.rebalance_count >= 1,
            "{shape}: surging AAA must breach ±5% band"
        );
        for ev in &resp.portfolio.rebalance_events {
            for (ticker, &target_pct) in &target_map {
                let after = ev.weights_after.get(ticker).copied().unwrap_or(0.0);
                assert!(
                    (after - target_pct).abs() < 0.05,
                    "{shape} on {}: weight_after[{ticker}] = {after:.3}% != target {target_pct:.3}%",
                    ev.date
                );
            }
        }
    }
}

#[test]
fn time_based_rebalance_triggers_strictly_on_monthly_quarterly_yearly_boundaries_across_all_portfolios()
 {
    // Full 2-year calendar (2022-01-03 through ~2024-01-10 = 530 trading days) with divergent
    // assets so every scheduled boundary actually has drift to trade back to target.
    let dates = trading_dates("2022-01-03", 530);
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0012_f64.powi(i as i32))
        .collect();
    let bbb: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 0.9998_f64.powi(i as i32))
        .collect();
    let ccc: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0005_f64.powi(i as i32))
        .collect();
    let ddd = vec![100.0; dates.len()];

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    for (cadence, min_events, max_events) in [
        (RebalanceCadence::Monthly, 23, 25),
        (RebalanceCadence::Quarterly, 7, 9),
        (RebalanceCadence::Yearly, 2, 2),
    ] {
        let strat = Strategy::TimeBasedRebalance {
            name: format!("Rebalance {cadence:?}"),
            schedule: RebalanceSchedule::Calendar { cadence },
        };

        for (shape, portfolio) in multi_asset_matrix(&[strat]) {
            let target_map: std::collections::HashMap<String, f64> = portfolio
                .effective_leaf_allocations()
                .into_iter()
                .map(|a| (a.ticker, a.weight))
                .collect();

            let resp = run_bt(
                portfolio,
                &md,
                10_000.0,
                RiskFreeRate::Fixed { rate_pct: 0.0 },
            );
            assert!(
                (min_events..=max_events).contains(&resp.portfolio.rebalance_count),
                "{shape} ({cadence:?}): expected {min_events}..={max_events} rebalances over 2 years, got {}",
                resp.portfolio.rebalance_count
            );

            for ev in &resp.portfolio.rebalance_events {
                for (ticker, &target_pct) in &target_map {
                    let after = ev.weights_after.get(ticker).copied().unwrap_or(0.0);
                    assert!(
                        (after - target_pct).abs() < 0.05,
                        "{shape} ({cadence:?}) on {}: {ticker} after={after:.2}% != target={target_pct:.2}%",
                        ev.date
                    );
                }
            }
        }
    }
}

#[test]
fn nested_portfolio_rebalance_rolls_up_child_triggers_and_nets_overlapping_ticker_trades() {
    // Two sibling sleeves both hold AAA:
    // - Sleeve 1: 50% AAA / 50% BBB with ±3% drift band. BBB rallies +40% -> Sleeve 1 wants to BUY AAA, SELL BBB.
    // - Sleeve 2: 50% AAA / 50% CCC with ±3% drift band. CCC drops -30% -> Sleeve 2 wants to SELL AAA, BUY CCC.
    // Parent has NO rebalance strategy of its own, yet rolls up both child triggers and emits at most
    // ONE netted trade per ticker (never both a Buy and a Sell of AAA on the same day!).
    let dates = trading_dates("2023-01-02", 60);
    let aaa = vec![100.0; dates.len()];
    let bbb: Vec<f64> = (0..dates.len()).map(|i| 100.0 + 0.7 * (i as f64)).collect();
    let ccc: Vec<f64> = (0..dates.len()).map(|i| 100.0 - 0.5 * (i as f64)).collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
    ]);

    let child_drift = Strategy::DriftBandRebalance {
        name: "Drift Band ±3%".to_string(),
        threshold_pct: 3.0,
    };

    let portfolio = Portfolio {
        name: "Overlapping Child Triggers".to_string(),
        slices: vec![
            portfolio_slice(
                Portfolio {
                    name: "Sleeve 1".to_string(),
                    slices: vec![ticker_slice("AAA", 50.0), ticker_slice("BBB", 50.0)],
                    strategies: vec![child_drift.clone()],
                },
                50.0,
            ),
            portfolio_slice(
                Portfolio {
                    name: "Sleeve 2".to_string(),
                    slices: vec![ticker_slice("AAA", 50.0), ticker_slice("CCC", 50.0)],
                    strategies: vec![child_drift],
                },
                50.0,
            ),
        ],
        strategies: vec![],
    };

    let resp = run_bt(
        portfolio,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert!(
        resp.portfolio.rebalance_count >= 1,
        "child sleeve drift triggers must roll up into parent rebalance events"
    );

    for ev in &resp.portfolio.rebalance_events {
        // Every ticker appears at most once in the day's netted trade list (no simultaneous buy + sell)
        let mut seen = std::collections::HashSet::new();
        for trade in &ev.trades {
            assert!(
                seen.insert(trade.ticker.as_str()),
                "duplicate un-netted trade for {} on {}: {:?}",
                trade.ticker,
                ev.date,
                ev.trades
            );
        }
        // Check opposing BBB sell & CCC buy both executed cleanly when both sleeves rebalanced
        let has_sell_bbb = ev
            .trades
            .iter()
            .any(|t| t.ticker == "BBB" && t.side == TradeSide::Sell);
        let has_buy_ccc = ev
            .trades
            .iter()
            .any(|t| t.ticker == "CCC" && t.side == TradeSide::Buy);
        assert!(
            has_sell_bbb || has_buy_ccc,
            "expected child sleeve trades on {}: {:?}",
            ev.date,
            ev.trades
        );
    }
}
