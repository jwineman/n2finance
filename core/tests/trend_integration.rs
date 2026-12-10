mod common;

use backtester_core::models::{RiskFreeRate, TrendRebalanceFreq};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::Strategy;
use common::{
    bars_from_prices, market_data_from, portfolio_matrix, portfolio_slice, run_bt, ticker_slice,
    trading_dates,
};

#[test]
fn trend_following_in_steady_uptrend_matches_buy_and_hold_across_all_portfolios() {
    let dates = trading_dates("2023-01-02", 180);
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.002_f64.powi(i as i32))
        .collect();
    let bbb: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0015_f64.powi(i as i32))
        .collect();
    let ccc: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0012_f64.powi(i as i32))
        .collect();
    let ddd: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.001_f64.powi(i as i32))
        .collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    let trend = Strategy::TrendFollowing {
        name: "Trend 10/40 Weekly".to_string(),
        fast_lookback_days: 10,
        slow_lookback_days: 40,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };

    let bh_list = portfolio_matrix(&[]);
    let trend_list = portfolio_matrix(&[trend]);

    for ((shape, bh_port), (_, trend_port)) in bh_list.into_iter().zip(trend_list) {
        let bh_resp = run_bt(
            bh_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 4.0 },
        );
        let trend_resp = run_bt(
            trend_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 4.0 },
        );

        assert_eq!(
            trend_resp.portfolio.rebalance_count, 0,
            "{shape}: steady uptrend should never trigger risk-off exit"
        );
        assert!(
            (trend_resp.portfolio.metrics.final_value - bh_resp.portfolio.metrics.final_value)
                .abs()
                < 1e-4,
            "{shape}: uptrend final value ({}) should match buy-and-hold ({})",
            trend_resp.portfolio.metrics.final_value,
            bh_resp.portfolio.metrics.final_value
        );
    }
}

#[test]
fn trend_following_in_downtrend_exits_to_cash_earns_risk_free_rate_and_caps_drawdown_across_all_portfolios()
 {
    // 200 trading days: short uptrend (days 0..45) followed by steep bear market (-50%).
    let dates = trading_dates("2023-01-02", 200);
    let make_bear = |slope_up: f64, slope_down: f64| -> Vec<f64> {
        let mut out = Vec::with_capacity(dates.len());
        let mut p = 100.0;
        for i in 0..dates.len() {
            out.push(p);
            p *= if i < 45 {
                1.0 + slope_up
            } else {
                1.0 - slope_down
            };
        }
        out
    };

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &make_bear(0.002, 0.006))),
        ("BBB", bars_from_prices(&dates, &make_bear(0.0015, 0.005))),
        ("CCC", bars_from_prices(&dates, &make_bear(0.0018, 0.0055))),
        ("DDD", bars_from_prices(&dates, &make_bear(0.0012, 0.0045))),
    ]);

    let trend = Strategy::TrendFollowing {
        name: "Trend 5/20 Weekly".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };

    let bh_list = portfolio_matrix(&[]);
    let trend_list = portfolio_matrix(&[trend]);

    for ((shape, bh_port), (_, trend_port)) in bh_list.into_iter().zip(trend_list) {
        let bh_resp = run_bt(
            bh_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 5.0 },
        );
        let trend_0rf = run_bt(
            trend_port.clone(),
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        let trend_5rf = run_bt(
            trend_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 5.0 },
        );

        assert!(
            trend_5rf.portfolio.rebalance_count >= 1,
            "{shape}: expected risk-off trend exit in bear market"
        );
        // Max drawdown is negative (e.g. -0.10 vs -0.50), so less severe drawdown is closer to 0
        assert!(
            trend_5rf.portfolio.metrics.max_drawdown
                > bh_resp.portfolio.metrics.max_drawdown + 0.15,
            "{shape}: trend max_dd ({:.3}) should be much shallower than buy-and-hold ({:.3})",
            trend_5rf.portfolio.metrics.max_drawdown,
            bh_resp.portfolio.metrics.max_drawdown
        );
        // While parked in cash, 5% RF earns strictly more than 0% RF
        assert!(
            trend_5rf.portfolio.metrics.final_value
                > trend_0rf.portfolio.metrics.final_value + 150.0,
            "{shape}: parked cash should accrue risk-free yield (5% RF={} vs 0% RF={})",
            trend_5rf.portfolio.metrics.final_value,
            trend_0rf.portfolio.metrics.final_value
        );
        // Final rebalance event records CASH weight
        let last_event = trend_5rf
            .portfolio
            .rebalance_events
            .last()
            .expect("exit event");
        assert!(
            last_event.weights_after.get("CASH").copied().unwrap_or(0.0) > 99.0,
            "{shape}: expected ~100% CASH after full bear exit, got {:?}",
            last_event.weights_after
        );
    }
}

#[test]
fn trend_following_reenters_on_recovery_crossover_and_captures_subsequent_upside() {
    // 260 trading days: up (0..40) -> crash (40..120) -> strong bull recovery (120..260).
    let dates = trading_dates("2023-01-02", 260);
    let mut prices = Vec::with_capacity(dates.len());
    let mut p = 100.0;
    for i in 0..dates.len() {
        prices.push(p);
        p *= if i < 40 {
            1.002
        } else if i < 120 {
            0.992
        } else {
            1.006
        };
    }

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &prices)),
        ("BBB", bars_from_prices(&dates, &prices)),
        ("CCC", bars_from_prices(&dates, &prices)),
        ("DDD", bars_from_prices(&dates, &prices)),
    ]);

    let trend = Strategy::TrendFollowing {
        name: "Trend 5/20 Weekly".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };

    for (shape, portfolio) in portfolio_matrix(&[trend]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert!(
            resp.portfolio.rebalance_events.len() >= 2,
            "{shape}: expected at least exit + re-entry events, got {}",
            resp.portfolio.rebalance_events.len()
        );
        // First transition moves to CASH, later transition re-enters equities (CASH ~0%)
        let first_cash = resp.portfolio.rebalance_events[0]
            .weights_after
            .get("CASH")
            .copied()
            .unwrap_or(0.0);
        let last_cash = resp
            .portfolio
            .rebalance_events
            .last()
            .expect("last event")
            .weights_after
            .get("CASH")
            .copied()
            .unwrap_or(0.0);
        assert!(first_cash > 99.0, "{shape}: expected exit to cash first");
        assert!(
            last_cash < 1.0,
            "{shape}: expected full re-entry on recovery, cash={last_cash}"
        );
        // Captures recovery upside well above the value locked in at exit
        let value_at_exit = resp.portfolio.rebalance_events[0].portfolio_value;
        assert!(
            resp.portfolio.metrics.final_value > value_at_exit * 1.4,
            "{shape}: expected re-entry to capture recovery upside (final={} vs exit={value_at_exit})",
            resp.portfolio.metrics.final_value
        );
    }
}

#[test]
fn trend_following_with_defensive_cash_ticker_routes_off_trend_exposure_to_defensive_etf_across_all_portfolios()
 {
    let dates = trading_dates("2023-01-02", 180);
    let mut risky = Vec::with_capacity(dates.len());
    let mut p = 100.0;
    for i in 0..dates.len() {
        risky.push(p);
        p *= if i < 40 { 1.002 } else { 0.994 };
    }
    // Defensive ETF rallies steadily (+25%) while risky assets fall
    let defensive: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 * 1.0015_f64.powi(i as i32))
        .collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &risky)),
        ("BBB", bars_from_prices(&dates, &risky)),
        ("CCC", bars_from_prices(&dates, &risky)),
        ("DDD", bars_from_prices(&dates, &risky)),
        ("SHY", bars_from_prices(&dates, &defensive)),
    ]);

    let trend_cash = Strategy::TrendFollowing {
        name: "Trend 5/20 -> Cash".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };
    let trend_shy = Strategy::TrendFollowing {
        name: "Trend 5/20 -> SHY".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: Some("SHY".to_string()),
    };

    for ((shape, cash_port), (_, shy_port)) in portfolio_matrix(&[trend_cash])
        .into_iter()
        .zip(portfolio_matrix(&[trend_shy]))
    {
        let cash_resp = run_bt(
            cash_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        let shy_resp = run_bt(
            shy_port,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );

        let exit_event = shy_resp
            .portfolio
            .rebalance_events
            .last()
            .expect("exit event");
        assert!(
            exit_event.weights_after.get("SHY").copied().unwrap_or(0.0) > 99.0,
            "{shape}: expected ~100% SHY after off-trend rotation, got {:?}",
            exit_event.weights_after
        );
        assert!(
            shy_resp.portfolio.metrics.final_value > cash_resp.portfolio.metrics.final_value * 1.10,
            "{shape}: rallying defensive ETF ({}) should beat 0% cash ({})",
            shy_resp.portfolio.metrics.final_value,
            cash_resp.portfolio.metrics.final_value
        );
    }
}

#[test]
fn trend_following_on_nested_sleeve_or_single_slice_isolates_exit_without_affecting_sibling_sleeves()
 {
    // Both AAA and BBB crash after day 40, while TrendFollowing is attached ONLY to the AAA sleeve.
    // AAA must rotate to CASH (~50% of portfolio) while BBB stays fully invested throughout!
    let dates = trading_dates("2023-01-02", 160);
    let mut crash = Vec::with_capacity(dates.len());
    let mut p = 100.0;
    for i in 0..dates.len() {
        crash.push(p);
        p *= if i < 40 { 1.002 } else { 0.993 };
    }
    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &crash)),
        ("BBB", bars_from_prices(&dates, &crash)),
    ]);

    let sleeve_trend = Strategy::TrendFollowing {
        name: "Trend 5/20 Weekly".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Weekly,
        cash_ticker: None,
    };

    let portfolio = Portfolio {
        name: "Isolated Sleeve Portfolio".to_string(),
        slices: vec![
            portfolio_slice(
                Portfolio {
                    name: "Trend AAA Sleeve".to_string(),
                    slices: vec![ticker_slice("AAA", 100.0)],
                    strategies: vec![sleeve_trend],
                },
                50.0,
            ),
            ticker_slice("BBB", 50.0),
        ],
        strategies: vec![],
    };

    let resp = run_bt(
        portfolio,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert_eq!(resp.portfolio.rebalance_events.len(), 1);
    let ev = &resp.portfolio.rebalance_events[0];

    // AAA exited to 0%, CASH took ~50%, and untouched BBB stayed ~50% (never traded!)
    assert!(
        ev.weights_after.get("AAA").copied().unwrap_or(0.0) < 0.01,
        "AAA should exit to 0%, got {:?}",
        ev.weights_after
    );
    assert!(
        ev.weights_after.get("BBB").copied().unwrap_or(0.0) > 45.0,
        "untouched BBB sleeve should remain invested, got {:?}",
        ev.weights_after
    );
    assert!(
        ev.weights_after.get("CASH").copied().unwrap_or(0.0) > 45.0,
        "AAA sleeve proceeds should move to CASH, got {:?}",
        ev.weights_after
    );
    assert!(
        ev.trades.iter().all(|t| t.ticker == "AAA"),
        "sibling ticker BBB must never be traded by AAA's sleeve strategy: {:?}",
        ev.trades
    );
}
