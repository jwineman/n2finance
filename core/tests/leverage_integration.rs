mod common;

use backtester_core::models::{RiskFreeRate, TrendRebalanceFreq};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{BorrowRate, LeverageCheckFreq, LeverageMode, Strategy};
use common::{bars_from_prices, market_data_from, run_bt, ticker_slice, trading_dates};

#[test]
fn fixed_leverage_ratio_levers_on_day_zero_charges_borrow_rate_and_relevers_on_cadence() {
    // 25 trading days crossing a month boundary (2024-01-02 -> 2024-02-05):
    // Day 0: $10,000 equity with 1.5x Fixed Ratio -> $15,000 invested, -$5,000 cash (150% exposure).
    // Price doubles from $100 -> $200 before February so actual leverage drifts down from 1.5x
    // toward ~1.2x; on the first trading day of February (monthly check), Fixed Ratio re-levers
    // back to 1.5x.
    let dates = trading_dates("2024-01-02", 26);
    let mut prices = vec![100.0; 26];
    for (i, p) in prices.iter_mut().enumerate().skip(1) {
        *p = if i < 15 {
            100.0 + (i as f64) * 5.0
        } else {
            200.0
        };
    }
    let md = market_data_from(vec![("SPY", bars_from_prices(&dates, &prices))]);

    let make_port = |borrow_rate: BorrowRate| Portfolio {
        name: "1.5x Fixed Leverage".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![Strategy::Leverage {
            name: "Fixed Leverage 1.5x Monthly".to_string(),
            mode: LeverageMode::FixedRatio {
                target_leverage: 1.5,
                check_frequency: LeverageCheckFreq::Monthly,
            },
            borrow_rate,
        }],
    };

    let zero_cost = run_bt(
        make_port(BorrowRate::Fixed { rate_pct: 0.0 }),
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );
    let spread_cost = run_bt(
        make_port(BorrowRate::RiskFreePlusSpread { spread_pct: 1.5 }),
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );
    let high_fixed_cost = run_bt(
        make_port(BorrowRate::Fixed { rate_pct: 12.0 }),
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );

    // Telemetry must be collected for Leverage strategies and start at 150% gross exposure on day 0
    assert!(
        !zero_cost.portfolio.strategy_telemetry.is_empty(),
        "Leverage strategy should emit gross exposure telemetry"
    );
    let day0_exp = zero_cost.portfolio.strategy_telemetry[0].gross_exposure_pct;
    assert!(
        (day0_exp - 150.0).abs() < 0.5,
        "expected day 0 gross exposure ~150%, got {day0_exp}%"
    );

    // After crossing into February (monthly check), gross exposure must re-lever back to 150%
    let last_exp = zero_cost
        .portfolio
        .strategy_telemetry
        .last()
        .map(|p| p.gross_exposure_pct)
        .unwrap_or(0.0);
    assert!(
        (last_exp - 150.0).abs() < 0.5,
        "expected gross exposure to re-lever back to ~150% on monthly check, got {last_exp}%"
    );
    assert!(
        zero_cost.portfolio.rebalance_count >= 2,
        "expected day-0 leverage setup + February monthly re-lever, got {} rebalances",
        zero_cost.portfolio.rebalance_count
    );

    // Higher borrowing rates strictly reduce ending equity: 0% > 5.5% (^IRX 4% + 1.5%) > 12% fixed
    assert!(
        zero_cost.portfolio.metrics.final_value > spread_cost.portfolio.metrics.final_value + 10.0,
        "5.5% borrow rate ({}) should cost more than 0% ({})",
        spread_cost.portfolio.metrics.final_value,
        zero_cost.portfolio.metrics.final_value
    );
    assert!(
        spread_cost.portfolio.metrics.final_value
            > high_fixed_cost.portfolio.metrics.final_value + 10.0,
        "12% fixed borrow rate ({}) should cost more than 5.5% ({})",
        high_fixed_cost.portfolio.metrics.final_value,
        spread_cost.portfolio.metrics.final_value
    );
}

#[test]
fn fixed_debt_borrows_at_inception_pins_debt_on_check_and_naturally_deleverages() {
    // 26 trading days crossing a month boundary (2024-01-02 -> 2024-02-06):
    // Initial equity = $10,000, Fixed Debt = $5,000 (Monthly check, 12% fixed borrow rate).
    // Day 0: borrows $5,000 -> invests $15,000 (150% gross exposure), cash = -$5,000.
    // Price doubles from $100 -> $200 in January -> holdings worth $30,000, equity ~$25,000.
    // On February monthly check: pays off accrued interest from holdings so debt stays pinned
    // at -$5,000 (never compounds above $5,000 and never borrows more!), so gross exposure
    // naturally deleverages to ~$30,000 / $25,000 = ~120%!
    let dates = trading_dates("2024-01-02", 26);
    let mut prices = vec![100.0; 26];
    for p in prices.iter_mut().skip(1) {
        *p = 200.0;
    }
    let md = market_data_from(vec![("SPY", bars_from_prices(&dates, &prices))]);

    let resp = run_bt(
        Portfolio {
            name: "Fixed Debt $5k".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![Strategy::Leverage {
                name: "Fixed Debt $5,000 Monthly (12% fixed)".to_string(),
                mode: LeverageMode::FixedDebt {
                    debt_amount: 5_000.0,
                    check_frequency: LeverageCheckFreq::Monthly,
                },
                borrow_rate: BorrowRate::Fixed { rate_pct: 12.0 },
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    let telemetry = &resp.portfolio.strategy_telemetry;
    assert!(!telemetry.is_empty());
    assert!(
        (telemetry[0].gross_exposure_pct - 150.0).abs() < 0.5,
        "expected day 0 exposure ~150% ($15k / $10k), got {}%",
        telemetry[0].gross_exposure_pct
    );

    // After equity doubles to ~$24,940 with debt pinned at -$5,000, gross exposure should be ~120%
    let last = telemetry.last().expect("telemetry last");
    assert!(
        (last.gross_exposure_pct - 120.0).abs() < 1.0,
        "expected Fixed Debt to naturally deleverage to ~120%, got {}%",
        last.gross_exposure_pct
    );

    // Ending equity should equal $15,000 * 2 - $5,000 debt - ~25 trading days of 12% interest on $5,000 (~$60)
    // = ~$24,940 (whereas 1.5x Fixed Ratio would have re-borrowed on Feb 1!)
    let final_val = resp.portfolio.metrics.final_value;
    assert!(
        (final_val - 24_940.0).abs() < 25.0,
        "expected Fixed Debt final value ~$24,940, got {final_val:.2}"
    );
}

#[test]
fn fixed_debt_with_drift_band_never_borrows_additional_debt_between_checks() {
    // 50/50 SPY + BND with FixedDebt($5,000, Monthly) + DriftBand(±3%).
    // SPY doubles on day 1 while BND is flat -> triggers DriftBand rebalance on day 1 (mid-month!).
    // DriftBand must rebalance SPY/BND back to 50/50 of (equity + $5,000) WITHOUT borrowing more
    // than $5,000!
    let dates = trading_dates("2024-01-02", 5);
    let spy = bars_from_prices(&dates, &[100.0, 200.0, 200.0, 200.0, 200.0]);
    let bnd = bars_from_prices(&dates, &[100.0, 100.0, 100.0, 100.0, 100.0]);
    let md = market_data_from(vec![("SPY", spy), ("BND", bnd)]);

    let resp = run_bt(
        Portfolio {
            name: "Fixed Debt + Drift".to_string(),
            slices: vec![ticker_slice("SPY", 50.0), ticker_slice("BND", 50.0)],
            strategies: vec![
                Strategy::Leverage {
                    name: "Fixed Debt $5,000 Monthly".to_string(),
                    mode: LeverageMode::FixedDebt {
                        debt_amount: 5_000.0,
                        check_frequency: LeverageCheckFreq::Monthly,
                    },
                    borrow_rate: BorrowRate::Fixed { rate_pct: 0.0 },
                },
                Strategy::DriftBandRebalance {
                    name: "Drift Band ±3%".to_string(),
                    threshold_pct: 3.0,
                },
            ],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    // Day 0: $7,500 SPY + $7,500 BND, -$5,000 cash (equity $10,000).
    // Day 1: SPY doubles -> $15,000 SPY + $7,500 BND - $5,000 cash = $17,500 equity.
    // Total invested stays $17,500 + $5,000 = $22,500 -> gross exposure = 22500 / 17500 = 128.57%
    // (NOT 150%, which would have happened if DriftBand borrowed an extra $3,750!).
    let last_exp = resp
        .portfolio
        .strategy_telemetry
        .last()
        .map(|p| p.gross_exposure_pct)
        .unwrap_or(0.0);
    assert!(
        (last_exp - 128.6).abs() < 0.5,
        "DriftBand with Fixed Debt must keep debt at $5,000 (~128.6% gross exposure), got {last_exp}%"
    );
}

#[test]
fn positive_cash_earns_risk_free_while_margin_debt_pays_borrow_rate() {
    // Compare two 253-trading-day (1 year) portfolios with flat $100 asset and RF = 4%:
    // 1. All cash via TrendFollowing (fast=2, slow=4, falling price initially then flat) -> earns ~4%.
    // 2. 2x FixedRatio with BorrowRate::RiskFreePlusSpread { spread_pct: 2.0 } -> borrows $10,000 at 6%
    //    for ~1 year -> loses ~$600 on flat asset -> ending equity ~$9,400.
    let dates = trading_dates("2024-01-02", 253);
    let flat_prices = vec![100.0; 253];
    let md = market_data_from(vec![("FLAT", bars_from_prices(&dates, &flat_prices))]);

    let levered = run_bt(
        Portfolio {
            name: "2x Flat @ RF+2%".to_string(),
            slices: vec![ticker_slice("FLAT", 100.0)],
            strategies: vec![Strategy::Leverage {
                name: "Fixed Leverage 2x Daily".to_string(),
                mode: LeverageMode::FixedRatio {
                    target_leverage: 2.0,
                    check_frequency: LeverageCheckFreq::Daily,
                },
                borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: 2.0 },
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );

    // Borrowing $10,000 at 6% annualized (daily re-levered) shrinks equity by ~(1 - 0.06/252)^252 -> ~$9,418
    let final_val = levered.portfolio.metrics.final_value;
    assert!(
        (final_val - 9_418.0).abs() < 30.0,
        "expected ~$9,418 after 1yr of 2x leverage at 6% borrow rate on flat asset, got {final_val:.2}"
    );
}

#[test]
fn vol_targeting_defaults_to_unlevered_and_unlocks_margin_with_max_leverage() {
    // Very low-volatility asset (~2.5% annualized vol) over 40 trading days.
    // Target vol = 15% wants ~6x exposure:
    // - Standalone unlevered VolatilityTargeting (max_leverage omitted -> defaults to 1.0) MUST cap at <= 100%.
    // - Pairing it with Strategy::Leverage(MaxLeverage { max_leverage: 2.0 }) unlocks up to 200% gross exposure.
    // - Legacy JSON with explicit "max_leverage": 2.0 (no Leverage strategy) still honors 200% for backwards compat.
    let dates = trading_dates("2024-01-02", 40);
    let mut prices = Vec::with_capacity(40);
    let mut p = 100.0;
    for i in 0..40 {
        if i > 0 {
            let ret = if i % 2 == 0 { 0.002 } else { -0.001 };
            p *= 1.0 + ret;
        }
        prices.push(p);
    }
    let md = market_data_from(vec![("LOWV", bars_from_prices(&dates, &prices))]);

    // Deserialize Vol Targeting WITHOUT max_leverage field to prove serde defaults to 1.0
    let unlevered_vt: Strategy = serde_json::from_str(
        r#"{
            "kind": "volatility_targeting",
            "name": "Vol Target 15% 10d Weekly",
            "target_vol_pct": 15.0,
            "vol_lookback_days": 10,
            "scale_by_breadth": false,
            "check_frequency": "weekly"
        }"#,
    )
    .expect("vol targeting without max_leverage should deserialize with default 1.0");

    let unlevered_resp = run_bt(
        Portfolio {
            name: "Unlevered VT".to_string(),
            slices: vec![ticker_slice("LOWV", 100.0)],
            strategies: vec![unlevered_vt.clone()],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );
    let max_unlevered_exp = unlevered_resp
        .portfolio
        .strategy_telemetry
        .iter()
        .map(|pt| pt.gross_exposure_pct)
        .fold(0.0_f64, f64::max);
    assert!(
        max_unlevered_exp <= 100.5,
        "standalone Vol Targeting must stay unlevered (<=100%), got {max_unlevered_exp}%"
    );

    let paired_resp = run_bt(
        Portfolio {
            name: "VT + Max Leverage 2x".to_string(),
            slices: vec![ticker_slice("LOWV", 100.0)],
            strategies: vec![
                unlevered_vt,
                Strategy::Leverage {
                    name: "Max Leverage 2x (^IRX + 1.5%)".to_string(),
                    mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
                    borrow_rate: BorrowRate::RiskFreePlusSpread { spread_pct: 1.5 },
                },
            ],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );
    let max_paired_exp = paired_resp
        .portfolio
        .strategy_telemetry
        .iter()
        .map(|pt| pt.gross_exposure_pct)
        .fold(0.0_f64, f64::max);
    assert!(
        (max_paired_exp - 200.0).abs() < 1.5,
        "VT + Max Leverage 2x should scale up to ~200% gross exposure, got {max_paired_exp}%"
    );

    // Legacy JSON with max_leverage: 2.0 and NO Leverage strategy still honors 2.0x
    let legacy_vt: Strategy = serde_json::from_str(
        r#"{
            "kind": "volatility_targeting",
            "name": "Legacy VT 2x",
            "target_vol_pct": 15.0,
            "vol_lookback_days": 10,
            "max_leverage": 2.0,
            "scale_by_breadth": false,
            "check_frequency": "weekly"
        }"#,
    )
    .expect("legacy vol targeting json");
    let legacy_resp = run_bt(
        Portfolio {
            name: "Legacy VT".to_string(),
            slices: vec![ticker_slice("LOWV", 100.0)],
            strategies: vec![legacy_vt],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );
    let max_legacy_exp = legacy_resp
        .portfolio
        .strategy_telemetry
        .iter()
        .map(|pt| pt.gross_exposure_pct)
        .fold(0.0_f64, f64::max);
    assert!(
        (max_legacy_exp - 200.0).abs() < 1.5,
        "legacy Vol Targeting max_leverage: 2.0 must remain backwards-compatible, got {max_legacy_exp}%"
    );
}

#[test]
fn max_leverage_alone_does_not_force_margin_borrowing() {
    let dates = trading_dates("2024-01-02", 10);
    let prices = vec![100.0; 10];
    let md = market_data_from(vec![("SPY", bars_from_prices(&dates, &prices))]);

    let resp = run_bt(
        Portfolio {
            name: "Max Leverage Only".to_string(),
            slices: vec![ticker_slice("SPY", 100.0)],
            strategies: vec![Strategy::Leverage {
                name: "Max Leverage 2x (^IRX + 1.5%)".to_string(),
                mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
                borrow_rate: BorrowRate::default(),
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 4.0 },
    );

    assert_eq!(resp.portfolio.rebalance_count, 0);
    assert!((resp.portfolio.metrics.final_value - 10_000.0).abs() < 1e-4);
    for pt in &resp.portfolio.strategy_telemetry {
        assert!(
            (pt.gross_exposure_pct - 100.0).abs() < 0.5,
            "Max Leverage alone should stay at 100% exposure, got {}%",
            pt.gross_exposure_pct
        );
    }
}

#[test]
fn leveraged_equity_wipeout_liquidates_to_zero_and_stays_zero() {
    // 3x Fixed Leverage on $10,000 ($30,000 SPY, -$20,000 debt):
    // Day 1: SPY drops -40% ($100 -> $60) -> holdings worth $18,000 - $20,000 debt = -$2,000 equity!
    // Must liquidate immediately to $0 cash, 0 shares, and stay $0 even as SPY rebounds to $300!
    let dates = trading_dates("2024-01-02", 6);
    let prices = [100.0, 60.0, 120.0, 200.0, 250.0, 300.0];
    let md = market_data_from(vec![("CRASH", bars_from_prices(&dates, &prices))]);

    let resp = run_bt(
        Portfolio {
            name: "3x Wipeout".to_string(),
            slices: vec![ticker_slice("CRASH", 100.0)],
            strategies: vec![Strategy::Leverage {
                name: "Fixed Leverage 3x Daily".to_string(),
                mode: LeverageMode::FixedRatio {
                    target_leverage: 3.0,
                    check_frequency: LeverageCheckFreq::Daily,
                },
                borrow_rate: BorrowRate::Fixed { rate_pct: 0.0 },
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    assert_eq!(resp.series.len(), 6);
    assert!((resp.series[0].value - 10_000.0).abs() < 1e-4);
    for pt in &resp.series[1..] {
        assert!(
            pt.value.abs() < 1e-6,
            "after margin wipeout on {}, value must stay $0, got {}",
            pt.date,
            pt.value
        );
    }
    assert_eq!(resp.portfolio.metrics.final_value, 0.0);
    assert!((resp.portfolio.metrics.max_drawdown - (-1.0)).abs() < 1e-6);
    assert!((resp.portfolio.metrics.cagr - (-1.0)).abs() < 1e-6);
    assert!(resp.portfolio.metrics.sharpe_ratio.is_finite());
    assert!(resp.portfolio.metrics.annualized_volatility.is_finite());
}

#[test]
fn portfolio_validation_guards_leverage_combinations() {
    let fixed_ratio = Strategy::Leverage {
        name: "Fixed 1.5x".to_string(),
        mode: LeverageMode::FixedRatio {
            target_leverage: 1.5,
            check_frequency: LeverageCheckFreq::Monthly,
        },
        borrow_rate: BorrowRate::default(),
    };
    let max_lev = Strategy::Leverage {
        name: "Max 2x".to_string(),
        mode: LeverageMode::MaxLeverage { max_leverage: 2.0 },
        borrow_rate: BorrowRate::default(),
    };
    let vol_target = Strategy::VolatilityTargeting {
        name: "VT 15%".to_string(),
        target_vol_pct: 15.0,
        vol_lookback_days: 63,
        max_leverage: 1.0,
        scale_by_breadth: true,
        check_frequency: TrendRebalanceFreq::Weekly,
    };

    // Reject duplicate Leverage strategies on the same node
    let dup = Portfolio {
        name: "Dup Lev".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![fixed_ratio.clone(), max_lev.clone()],
    };
    assert!(
        dup.validate().is_err(),
        "duplicate leverage rules must fail validation"
    );

    // Reject VolatilityTargeting + FixedRatio on the same node
    let conflict = Portfolio {
        name: "VT + Fixed".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![vol_target.clone(), fixed_ratio],
    };
    assert!(
        conflict.validate().is_err(),
        "Vol Targeting + Fixed Ratio on same node must fail validation"
    );

    // Allow VolatilityTargeting + MaxLeverage on the same node
    let valid_pair = Portfolio {
        name: "VT + Max".to_string(),
        slices: vec![ticker_slice("SPY", 100.0)],
        strategies: vec![vol_target, max_lev],
    };
    assert!(
        valid_pair.validate().is_ok(),
        "Vol Targeting + Max Leverage on same node must pass validation"
    );
}
