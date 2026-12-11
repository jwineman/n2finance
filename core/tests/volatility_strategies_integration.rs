mod common;

use backtester_core::models::{RiskFreeRate, TrendRebalanceFreq};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{BorrowRate, LeverageMode, Strategy, VolTargetMode};
use common::{
    bars_from_prices, market_data_from, multi_asset_matrix, run_bt, ticker_slice, trading_dates,
};

/// Generates a deterministic oscillating series with controlled daily volatility `daily_amp`.
fn oscillating_prices(count: usize, daily_amp: f64, drift: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(count);
    let mut p = 100.0;
    for i in 0..count {
        out.push(p);
        let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
        p *= 1.0 + drift + sign * daily_amp;
    }
    out
}

#[test]
fn risk_parity_weights_assets_inversely_to_realized_volatility_across_multi_asset_and_nested_portfolios()
 {
    // AAA is high-volatility (~4% daily swings), BBB is low-volatility (~0.4% daily swings),
    // CCC is medium (~1.5%), DDD is low (~0.5%).
    // Risk Parity (1/σ) must overweight low-vol BBB compared to high-vol AAA across all shapes!
    let dates = trading_dates("2023-01-02", 120);
    let md = market_data_from(vec![
        (
            "AAA",
            bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.04, 0.0004)),
        ),
        (
            "BBB",
            bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.004, 0.0002)),
        ),
        (
            "CCC",
            bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.015, 0.0003)),
        ),
        (
            "DDD",
            bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.005, 0.0002)),
        ),
    ]);

    let rp = Strategy::RiskParity {
        name: "Risk Parity 20d Weekly".to_string(),
        vol_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
    };

    for (shape, portfolio) in multi_asset_matrix(&[rp]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert!(
            !resp.portfolio.rebalance_events.is_empty(),
            "{shape}: risk parity must rebalance once lookback window warms up"
        );
        let last = resp.portfolio.rebalance_events.last().expect("rp event");
        let w_aaa = last.weights_after.get("AAA").copied().unwrap_or(0.0);
        let w_bbb = last.weights_after.get("BBB").copied().unwrap_or(0.0);
        let w_ccc = last.weights_after.get("CCC").copied().unwrap_or(0.0);
        let w_ddd = last.weights_after.get("DDD").copied().unwrap_or(0.0);
        match shape {
            "two_asset_60_40" | "four_asset_uneven" => {
                // Direct leaf sleeves: low-vol BBB outweighs high-vol AAA under 1/σ risk parity
                assert!(
                    w_bbb > w_aaa,
                    "{shape}: low-vol BBB ({w_bbb:.1}%) should outweigh high-vol AAA ({w_aaa:.1}%)"
                );
            }
            "nested_two_level" => {
                // Root RiskParity sizes Core(60% AAA / 40% BBB) vs lower-vol Alt(50% CCC / 50% DDD):
                // Alt sleeve gets a higher weight than higher-vol Core sleeve!
                let w_core = w_aaa + w_bbb;
                let w_alt = w_ccc + w_ddd;
                assert!(
                    w_alt > w_core,
                    "{shape}: lower-vol Alt sleeve ({w_alt:.1}%) should outweigh Core sleeve ({w_core:.1}%)"
                );
            }
            "nested_overlapping" => {
                // Root RiskParity sizes Sleeve1(60% AAA / 40% BBB) vs lower-vol Sleeve2(40% AAA / 60% CCC)
                assert!(
                    w_ccc > w_bbb,
                    "{shape}: lower-vol Sleeve2 should get higher weight (CCC={w_ccc:.1}% vs BBB={w_bbb:.1}%)"
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn vol_targeting_delevers_in_high_vol_and_applies_bounded_leverage_with_rf_borrowing_in_low_vol() {
    let dates = trading_dates("2023-01-02", 140);

    // 1. High-vol market (~48% annualized vol) with 12% target vol -> scales DOWN to ~25% invested, ~75% CASH
    let high_vol_md = market_data_from(vec![(
        "AAA",
        bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.03, 0.0002)),
    )]);
    let vt = Strategy::VolatilityTargeting {
        name: "Vol Target 12% 20d".to_string(),
        target_vol_pct: 12.0,
        vol_lookback_days: 20,
        target_mode: VolTargetMode::Fixed,
        check_frequency: TrendRebalanceFreq::Weekly,
    };
    let max_lev = Strategy::Leverage {
        name: "Max Leverage 2x".to_string(),
        mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
        borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: 0.0 },
    };
    let port = Portfolio {
        name: "Single Asset".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: vec![vt, max_lev],
    };

    let high_resp = run_bt(
        port.clone(),
        &high_vol_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let high_last = high_resp
        .portfolio
        .rebalance_events
        .last()
        .expect("vol target rebalance");
    let high_cash = high_last.weights_after.get("CASH").copied().unwrap_or(0.0);
    assert!(
        high_cash > 50.0,
        "high-vol regime should delever into CASH, got weights={:?}",
        high_last.weights_after
    );

    // 2. Low-vol steadily rising market (~4% annualized vol) with 12% target vol & max 2.0x leverage ->
    // scales UP to bounded 2.0x exposure (CASH ~ -100%), and borrowing at 6% RF costs strictly more
    // than borrowing at 0% RF.
    let low_vol_md = market_data_from(vec![(
        "AAA",
        bars_from_prices(&dates, &oscillating_prices(dates.len(), 0.0025, 0.0008)),
    )]);
    let low_0rf = run_bt(
        port.clone(),
        &low_vol_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let low_6rf = run_bt(
        port,
        &low_vol_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 6.0 },
    );

    let low_last = low_0rf
        .portfolio
        .rebalance_events
        .last()
        .expect("levered rebalance");
    let levered_aaa = low_last.weights_after.get("AAA").copied().unwrap_or(0.0);
    assert!(
        (180.0..=205.0).contains(&levered_aaa),
        "low-vol regime should cap leverage at 2x (~200%), got AAA={levered_aaa:.1}%"
    );
    assert!(
        low_0rf.portfolio.metrics.final_value > low_6rf.portfolio.metrics.final_value + 100.0,
        "6% margin borrowing cost should reduce ending wealth vs 0% RF (0%={}, 6%={})",
        low_0rf.portfolio.metrics.final_value,
        low_6rf.portfolio.metrics.final_value
    );
}

#[test]
fn prometheus_pipeline_risk_parity_trend_and_breadth_vol_target_composes_identically_regardless_of_order()
 {
    // 220 trading days with mixed regimes (uptrend, drawdown, rebound) and distinct volatilities.
    let dates = trading_dates("2023-01-02", 220);
    let make_regime = |vol: f64, phase_shift: usize| -> Vec<f64> {
        let mut out = Vec::with_capacity(dates.len());
        let mut p = 100.0;
        for i in 0..dates.len() {
            out.push(p);
            let trend = if i < 70 {
                0.0018
            } else if i < 140 {
                -0.0028
            } else {
                0.0022
            };
            let osc = if (i + phase_shift).is_multiple_of(2) {
                vol
            } else {
                -vol
            };
            p *= 1.0 + trend + osc;
        }
        out
    };

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &make_regime(0.015, 0))),
        ("BBB", bars_from_prices(&dates, &make_regime(0.004, 1))),
        ("CCC", bars_from_prices(&dates, &make_regime(0.009, 0))),
        ("DDD", bars_from_prices(&dates, &make_regime(0.006, 1))),
    ]);

    let rp = Strategy::RiskParity {
        name: "Risk Parity 20d Weekly".to_string(),
        vol_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
    };
    let trend = Strategy::TrendFollowing {
        name: "Trend 10/35 Weekly".to_string(),
        fast_lookback_days: 10,
        slow_lookback_days: 35,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };
    let vt = Strategy::VolatilityTargeting {
        name: "Vol Target 15% 20d Breadth".to_string(),
        target_vol_pct: 15.0,
        vol_lookback_days: 20,
        target_mode: VolTargetMode::BreadthScaled,
        check_frequency: TrendRebalanceFreq::Weekly,
    };
    let max_lev = Strategy::Leverage {
        name: "Max Leverage 2x (^IRX + 1.5%)".to_string(),
        mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
        borrow_rate: BorrowRate::default(),
    };

    let canonical = vec![rp.clone(), trend.clone(), vt.clone(), max_lev.clone()];
    let reversed = vec![max_lev, vt, trend, rp];

    for ((shape, port_a), (_, port_b)) in multi_asset_matrix(&canonical)
        .into_iter()
        .zip(multi_asset_matrix(&reversed))
    {
        let resp_a = run_bt(port_a, &md, 10_000.0, RiskFreeRate::Fixed { rate_pct: 4.0 });
        let resp_b = run_bt(port_b, &md, 10_000.0, RiskFreeRate::Fixed { rate_pct: 4.0 });

        assert!(
            resp_a.portfolio.rebalance_count > 0,
            "{shape}: Prometheus pipeline should actively rebalance"
        );
        assert!(
            (resp_a.portfolio.metrics.final_value - resp_b.portfolio.metrics.final_value).abs()
                < 1e-6,
            "{shape}: strategy attachment order changed final_value ({} vs {})",
            resp_a.portfolio.metrics.final_value,
            resp_b.portfolio.metrics.final_value
        );
        assert_eq!(
            resp_a.portfolio.rebalance_count, resp_b.portfolio.rebalance_count,
            "{shape}: strategy attachment order changed rebalance_count"
        );
    }
}
