mod common;

use backtester_core::models::RiskFreeRate;
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{DividendPolicy, Strategy};
use common::{
    bars_from_prices, bars_with_dividends, market_data_from, portfolio_slice, run_bt, ticker_slice,
    trading_dates,
};

#[test]
fn default_dividends_water_fill_underweight_slices_and_differ_from_drip_on_rebound() {
    // 5 trading days:
    // - DIVP (50% target): flat total return ($100 adj_close), pays 10% ex-div on day 2
    //   (ex-div price drops to $90, cash dividend = $10/share -> $500 cash on $5,000 slice).
    // - GROW (50% target): drops to $80 on day 1-2 (underweight at $4,000 vs DIVP $4,500),
    //   then rebounds +50% to $120 on day 3-4.
    //
    // Under default water-fill:
    //   Day 2: DIVP ex-div value = $4,500, GROW = $4,000, cash div = $500.
    //   Water-fill directs ALL $500 into underweight GROW -> GROW becomes $4,500 (56.25 shares @ $80).
    //   Day 4 (GROW -> $120): DIVP = $4,500, GROW = 56.25 * $120 = $6,750 -> total = $11,250!
    //
    // Under DRIP strategy:
    //   Day 2: $500 reinvests back into DIVP -> DIVP = $5,000, GROW = $4,000 (50 shares @ $80).
    //   Day 4 (GROW -> $120): DIVP = $5,000, GROW = 50 * $120 = $6,000 -> total = $11,000!
    let dates = trading_dates("2024-01-02", 5);
    let divp_bars = bars_with_dividends(&dates, &[100.0, 100.0, 100.0, 100.0, 100.0], &[(2, 0.10)]);
    let grow_bars = bars_from_prices(&dates, &[100.0, 80.0, 80.0, 120.0, 120.0]);
    let md = market_data_from(vec![("DIVP", divp_bars), ("GROW", grow_bars)]);

    let waterfill_port = Portfolio {
        name: "Default Water-Fill".to_string(),
        slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
        strategies: vec![],
    };
    let drip_port = Portfolio {
        name: "DRIP Portfolio".to_string(),
        slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
        strategies: vec![Strategy::DividendReinvestment {
            name: "Dividend Reinvestment (DRIP)".to_string(),
            policy: DividendPolicy::Drip,
        }],
    };

    let wf_resp = run_bt(
        waterfill_port,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let drip_resp = run_bt(
        drip_port,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    // Neither mode should count dividend reinvestment as a rebalance event
    assert_eq!(wf_resp.portfolio.rebalance_count, 0);
    assert_eq!(drip_resp.portfolio.rebalance_count, 0);
    assert!(wf_resp.portfolio.rebalance_events.is_empty());
    assert!(drip_resp.portfolio.rebalance_events.is_empty());

    // Exact ending values verify water-fill vs DRIP cash routing
    assert!(
        (wf_resp.portfolio.metrics.final_value - 11_250.0).abs() < 1e-4,
        "expected default water-fill final_value=$11,250, got {}",
        wf_resp.portfolio.metrics.final_value
    );
    assert!(
        (drip_resp.portfolio.metrics.final_value - 11_000.0).abs() < 1e-4,
        "expected DRIP final_value=$11,000, got {}",
        drip_resp.portfolio.metrics.final_value
    );
}

#[test]
fn dividend_water_fill_heals_drift_and_avoids_taxable_drift_rebalance() {
    // 50/50 DIVP + GROW with ±4% drift band:
    // Day 1: DIVP stays $100 ($5,000), GROW drops to $93 ($4,650 -> 48.19%, inside ±4% band).
    // Day 2: DIVP pays 10% dividend ($500 cash, ex-div $4,500) while GROW drops slightly to $90 ($4,500).
    // - Under default water-fill: DIVP is $4,500 and GROW is $4,500 (50/50!), $500 splits 50/50 -> ZERO drift breach, 0 rebalances!
    // - Under DRIP: DIVP stays $5,000 and GROW is $4,500 (52.63% / 47.37% -> 2.63% drift).
    //   Now make GROW drop to $85 on day 2:
    //   - DRIP: DIVP=$5,000 vs GROW=$4,250 -> DIVP is 54.05% (4.05% drift > ±4% band -> REBALANCES!).
    //   - Water-Fill: DIVP=$4,500 vs GROW=$4,250 -> $250 of dividend heals GROW to $4,500, remaining $250 splits 50/50 -> exact 50/50, 0 rebalances!
    let dates = trading_dates("2024-01-02", 4);
    let divp_bars = bars_with_dividends(&dates, &[100.0, 100.0, 100.0, 100.0], &[(2, 0.10)]);
    let grow_bars = bars_from_prices(&dates, &[100.0, 95.0, 85.0, 85.0]);
    let md = market_data_from(vec![("DIVP", divp_bars), ("GROW", grow_bars)]);

    let drift = Strategy::DriftBandRebalance {
        name: "Drift Band ±4%".to_string(),
        threshold_pct: 4.0,
    };

    let wf_resp = run_bt(
        Portfolio {
            name: "Water-Fill + Drift".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
            strategies: vec![drift.clone()],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let drip_resp = run_bt(
        Portfolio {
            name: "DRIP + Drift".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
            strategies: vec![
                drift,
                Strategy::DividendReinvestment {
                    name: "Dividend Reinvestment (DRIP)".to_string(),
                    policy: DividendPolicy::Drip,
                },
            ],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    assert_eq!(
        wf_resp.portfolio.rebalance_count, 0,
        "water-fill dividends should heal drift before the ±4% band triggers"
    );
    assert_eq!(
        drip_resp.portfolio.rebalance_count, 1,
        "DRIP should leave DIVP overweight and trigger the ±4% drift band"
    );
}

#[test]
fn dividend_reinvestment_creates_new_cost_basis_tax_lots_and_prevents_double_taxation() {
    // Buy 100% DIVP at $100 ($10,000 cost basis, 100 shares).
    // Day 2: DIVP adj_close jumps to $110 via a 10/110 (~9.0909%) dividend so ex-div price stays $100:
    //   - Ex-div value of original 100 shares = $10,000 ($100/sh)
    //   - Cash dividend = $1,000 -> buys 10 new shares at $100/sh ($1,000 cost basis, acquired day 2)
    //   - Total = 110 shares worth $11,000.
    // Day 3: Price rises to $120/sh -> total value = 110 * $120 = $13,200.
    //   - True capital gain if 100% sold = $13,200 - ($10,000 + $1,000) = $2,200 (NOT $3,200!).
    // Force a full liquidation on day 3 via a Trend Following strategy or check partial sale via Drift Band!
    // Use 50/50 DIVP + FLAT where DIVP has a big gain + dividend, then Drift Band sells part of DIVP:
    // Actually simplest exact test: 50/50 DIVP + CASH_PROXY (no div) with ±2% drift band:
    // Day 0: $5,000 DIVP (50 sh @ $100), $5,000 FLAT (50 sh @ $100).
    // Day 2 (DRIP): DIVP pays $500 cash dividend while ex-div price stays $100 -> buys 5 new shares @ $100!
    //   - DIVP now owns 55 shares @ $100 = $5,500 (52.38% vs 50% -> +2.38% drift > ±2% band!).
    //   - Drift Band sells $250 of DIVP (2.5 shares @ $100) to rebalance back to 50/50 ($5,250 each).
    //   - Because BOTH original lot (50 sh @ $100) and dividend lot (5 sh @ $100) have $100 cost basis,
    //     selling 2.5 shares @ $100 MUST realize exactly $0.00 capital gain (no bogus gain from dividend)!
    let dates = trading_dates("2024-01-02", 4);
    let y = 1.0 / 11.0; // adj_close = 110, factor = 10/11 -> ex-div close = 100.0 exact!
    let divp_bars = bars_with_dividends(&dates, &[100.0, 100.0, 110.0, 110.0], &[(2, y)]);
    let flat_bars = bars_from_prices(&dates, &[100.0, 100.0, 100.0, 100.0]);
    let md = market_data_from(vec![("DIVP", divp_bars), ("FLAT", flat_bars.clone())]);

    let resp = run_bt(
        Portfolio {
            name: "DRIP Tax Basis Check".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("FLAT", 50.0)],
            strategies: vec![
                Strategy::DriftBandRebalance {
                    name: "Drift Band ±2%".to_string(),
                    threshold_pct: 2.0,
                },
                Strategy::DividendReinvestment {
                    name: "Dividend Reinvestment (DRIP)".to_string(),
                    policy: DividendPolicy::Drip,
                },
            ],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    assert_eq!(resp.portfolio.rebalance_count, 1);
    let total_fifo_st: f64 = resp
        .portfolio
        .realized_gains
        .iter()
        .map(|g| g.fifo.short_term)
        .sum();
    let total_hifo_st: f64 = resp
        .portfolio
        .realized_gains
        .iter()
        .map(|g| g.hifo.short_term)
        .sum();
    assert!(
        total_fifo_st.abs() < 1e-4,
        "selling DIVP at flat ex-div price $100 must realize $0 FIFO gain, got {total_fifo_st}"
    );
    assert!(
        total_hifo_st.abs() < 1e-4,
        "selling DIVP at flat ex-div price $100 must realize $0 HIFO gain, got {total_hifo_st}"
    );

    // Now test HIFO vs FIFO when DIVP's price rises BEFORE the dividend and sells AFTER:
    // Day 0: buy 50 sh @ $100. Day 1: price rises to $120. Day 2: 10% div @ ex-div $120 buys shares @ $120 cost basis.
    // Day 2: Drift rebalance sells shares @ $120 -> HIFO sells the $120 dividend lot ($0 gain), while FIFO sells $100 lot (+$20/sh gain)!
    let divp_rising = bars_with_dividends(
        &dates,
        &[100.0, 120.0, 120.0 / (1.0 - 0.10), 120.0 / (1.0 - 0.10)],
        &[(2, 0.10)],
    );
    let md_rising = market_data_from(vec![("DIVP", divp_rising), ("FLAT", flat_bars)]);
    let resp_rising = run_bt(
        Portfolio {
            name: "DRIP HIFO vs FIFO".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("FLAT", 50.0)],
            strategies: vec![
                Strategy::DriftBandRebalance {
                    name: "Drift Band ±2%".to_string(),
                    threshold_pct: 2.0,
                },
                Strategy::DividendReinvestment {
                    name: "Dividend Reinvestment (DRIP)".to_string(),
                    policy: DividendPolicy::Drip,
                },
            ],
        },
        &md_rising,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    let fifo_gain: f64 = resp_rising
        .portfolio
        .realized_gains
        .iter()
        .map(|g| g.fifo.short_term + g.fifo.long_term)
        .sum();
    let hifo_gain: f64 = resp_rising
        .portfolio
        .realized_gains
        .iter()
        .map(|g| g.hifo.short_term + g.hifo.long_term)
        .sum();
    assert!(
        fifo_gain > 50.0,
        "FIFO should sell original $100 lot at $120 for positive gain, got {fifo_gain}"
    );
    assert!(
        hifo_gain < fifo_gain - 50.0,
        "HIFO should sell the higher-basis $120 dividend lot first (hifo={hifo_gain} vs fifo={fifo_gain})"
    );
}

#[test]
fn nested_portfolio_supports_default_water_fill_and_scoped_or_root_drip() {
    // Parent (50% Income Sleeve + 50% Growth):
    // - Income Sleeve (child portfolio): 100% DIVP (pays 10% dividend on day 2, flat $100 total return)
    // - Growth: 100% GROW (drops to $80 on day 1-2, rebounds to $120 on day 3-4)
    // 1. Default (no DRIP): Income Sleeve's $500 dividend bubbles up and water-fills underweight GROW -> $11,250.
    // 2. Child sleeve has DRIP: Income Sleeve DRIPs its $500 back into DIVP -> $11,000.
    // 3. Root has DRIP: applies recursively to Income Sleeve -> $11,000.
    let dates = trading_dates("2024-01-02", 5);
    let divp_bars = bars_with_dividends(&dates, &[100.0, 100.0, 100.0, 100.0, 100.0], &[(2, 0.10)]);
    let grow_bars = bars_from_prices(&dates, &[100.0, 80.0, 80.0, 120.0, 120.0]);
    let md = market_data_from(vec![("DIVP", divp_bars), ("GROW", grow_bars)]);

    let income_default = Portfolio {
        name: "Income Sleeve".to_string(),
        slices: vec![ticker_slice("DIVP", 100.0)],
        strategies: vec![],
    };
    let income_drip = Portfolio {
        name: "Income Sleeve DRIP".to_string(),
        slices: vec![ticker_slice("DIVP", 100.0)],
        strategies: vec![Strategy::DividendReinvestment {
            name: "Dividend Reinvestment (DRIP)".to_string(),
            policy: DividendPolicy::Drip,
        }],
    };

    let nested_wf = run_bt(
        Portfolio {
            name: "Nested Default".to_string(),
            slices: vec![
                portfolio_slice(income_default.clone(), 50.0),
                ticker_slice("GROW", 50.0),
            ],
            strategies: vec![],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let nested_child_drip = run_bt(
        Portfolio {
            name: "Nested Child DRIP".to_string(),
            slices: vec![
                portfolio_slice(income_drip, 50.0),
                ticker_slice("GROW", 50.0),
            ],
            strategies: vec![],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let nested_root_drip = run_bt(
        Portfolio {
            name: "Nested Root DRIP".to_string(),
            slices: vec![
                portfolio_slice(income_default, 50.0),
                ticker_slice("GROW", 50.0),
            ],
            strategies: vec![Strategy::DividendReinvestment {
                name: "Dividend Reinvestment (DRIP)".to_string(),
                policy: DividendPolicy::Drip,
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );

    assert!(
        (nested_wf.portfolio.metrics.final_value - 11_250.0).abs() < 1e-4,
        "nested default water-fill should route child dividend to underweight sibling GROW ($11,250), got {}",
        nested_wf.portfolio.metrics.final_value
    );
    assert!(
        (nested_child_drip.portfolio.metrics.final_value - 11_000.0).abs() < 1e-4,
        "nested child DRIP should keep dividend in child sleeve ($11,000), got {}",
        nested_child_drip.portfolio.metrics.final_value
    );
    assert!(
        (nested_root_drip.portfolio.metrics.final_value - 11_000.0).abs() < 1e-4,
        "nested root DRIP should apply recursively ($11,000), got {}",
        nested_root_drip.portfolio.metrics.final_value
    );
}

#[test]
fn explicit_water_fill_strategy_matches_default_dividend_behavior_and_overrides_parent_drip() {
    let dates = trading_dates("2024-01-02", 5);
    let divp_bars = bars_with_dividends(&dates, &[100.0, 100.0, 100.0, 100.0, 100.0], &[(2, 0.10)]);
    let grow_bars = bars_from_prices(&dates, &[100.0, 80.0, 80.0, 120.0, 120.0]);
    let md = market_data_from(vec![("DIVP", divp_bars), ("GROW", grow_bars)]);

    // 1. Explicit WaterFill at root must be bit-for-bit equivalent to default (no dividend strategy).
    let implicit_default = run_bt(
        Portfolio {
            name: "Implicit Default".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
            strategies: vec![],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let explicit_wf = run_bt(
        Portfolio {
            name: "Explicit WaterFill".to_string(),
            slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
            strategies: vec![Strategy::DividendReinvestment {
                name: "Dividend Reinvestment (Water-Fill)".to_string(),
                policy: DividendPolicy::WaterFill,
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert!(
        (explicit_wf.portfolio.metrics.final_value
            - implicit_default.portfolio.metrics.final_value)
            .abs()
            < 1e-9,
        "explicit WaterFill ({}) must match implicit default ({})",
        explicit_wf.portfolio.metrics.final_value,
        implicit_default.portfolio.metrics.final_value
    );

    // 2. Nested child with explicit WaterFill overrides a DRIP parent:
    //    - Parent ($10,000, DRIP): 50% Sleeve (50/50 DIVP + GROW, explicit WaterFill) + 50% DIVP (inherits DRIP)
    //    - Outer DIVP ($5,000): DRIPs its $500 dividend into DIVP -> stays $5,000
    //    - Inner Sleeve ($5,000): $2,500 DIVP + $2,500 GROW; GROW drops to $2,000 on day 2,
    //      inner DIVP pays $250 dividend which water-fills inner GROW (+3.125 sh @ $80 -> +$375 @ $120).
    //      Inner final = $2,500 (DIVP) + $3,000 (initial GROW) + $375 (reinvested GROW) = $5,875?
    //      Wait: inner DIVP post-div is $2,250, inner GROW is $3,000 + $375 = $3,375 -> inner = $5,625.
    //      Total = $5,000 (outer DRIP DIVP) + $5,625 (inner WaterFill sleeve) = $10,625.
    //      (If parent DRIP had not been overridden, inner would be $5,500 -> total $10,500.)
    let child_wf_sleeve = Portfolio {
        name: "WaterFill Sleeve".to_string(),
        slices: vec![ticker_slice("DIVP", 50.0), ticker_slice("GROW", 50.0)],
        strategies: vec![Strategy::DividendReinvestment {
            name: "Dividend Reinvestment (Water-Fill)".to_string(),
            policy: DividendPolicy::WaterFill,
        }],
    };
    let parent_drip_child_wf = run_bt(
        Portfolio {
            name: "Parent DRIP + Child WaterFill".to_string(),
            slices: vec![
                portfolio_slice(child_wf_sleeve, 50.0),
                ticker_slice("DIVP", 50.0),
            ],
            strategies: vec![Strategy::DividendReinvestment {
                name: "Dividend Reinvestment (DRIP)".to_string(),
                policy: DividendPolicy::Drip,
            }],
        },
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    assert!(
        (parent_drip_child_wf.portfolio.metrics.final_value - 10_625.0).abs() < 1e-4,
        "child explicit WaterFill should override parent DRIP within its sleeve ($10,625), got {}",
        parent_drip_child_wf.portfolio.metrics.final_value
    );
}
