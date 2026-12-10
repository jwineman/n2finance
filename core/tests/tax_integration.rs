mod common;

use backtester_core::models::{RiskFreeRate, TrendRebalanceFreq};
use backtester_core::portfolio::Portfolio;
use backtester_core::strategy::{CashFlowDirection, DcaFrequency, Strategy};
use common::{
    bars_from_prices, market_data_from, netted_tax_dollars, portfolio_matrix, run_bt, ticker_slice,
    trading_dates,
};

fn sum_realized_gains(resp: &backtester_core::models::BacktestResponse) -> (f64, f64, f64, f64) {
    let mut fifo_st = 0.0;
    let mut fifo_lt = 0.0;
    let mut hifo_st = 0.0;
    let mut hifo_lt = 0.0;
    for day in &resp.portfolio.realized_gains {
        fifo_st += day.fifo.short_term;
        fifo_lt += day.fifo.long_term;
        hifo_st += day.hifo.short_term;
        hifo_lt += day.hifo.long_term;
    }
    (fifo_st, fifo_lt, hifo_st, hifo_lt)
}

#[test]
fn short_term_gains_within_365_days_realize_exact_st_dollars_and_zero_lt_across_all_portfolios() {
    // 140 trading days (~200 calendar days, strictly <= 365 days):
    // Ramp smoothly from $100 -> $160 over days 0..100, then pull back so 5d MA crosses below 20d MA
    // while price is still well above $100 (realizing a pure short-term gain).
    let dates = trading_dates("2023-01-02", 140);
    let mut prices = Vec::with_capacity(dates.len());
    for i in 0..dates.len() {
        let p = if i <= 100 {
            100.0 + 0.6 * (i as f64) // 100 -> 160
        } else {
            160.0 - 1.2 * ((i - 100) as f64) // 160 -> 113.2
        };
        prices.push(p);
    }

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &prices)),
        ("BBB", bars_from_prices(&dates, &prices)),
        ("CCC", bars_from_prices(&dates, &prices)),
        ("DDD", bars_from_prices(&dates, &prices)),
    ]);

    let trend = Strategy::TrendFollowing {
        name: "Trend 5/20 Daily".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Daily,
        cash_ticker: None,
    };

    for (shape, portfolio) in portfolio_matrix(&[trend]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        // Dual-window trend exits in 2 steps: 50% sold when fast flips negative, remaining 50% when slow flips
        assert_eq!(
            resp.portfolio.rebalance_events.len(),
            2,
            "{shape}: expected dual-window 50% + 50% risk-off exit events"
        );
        let exit_idx_1 = dates
            .iter()
            .position(|d| d == &resp.portfolio.rebalance_events[0].date)
            .expect("exit 1 date in calendar");
        let exit_idx_2 = dates
            .iter()
            .position(|d| d == &resp.portfolio.rebalance_events[1].date)
            .expect("exit 2 date in calendar");
        let expected_gain = 5_000.0 * (prices[exit_idx_1] / 100.0 - 1.0)
            + 5_000.0 * (prices[exit_idx_2] / 100.0 - 1.0);

        let (fifo_st, fifo_lt, hifo_st, hifo_lt) = sum_realized_gains(&resp);
        assert!(
            (fifo_st - expected_gain).abs() < 1e-4,
            "{shape}: FIFO short-term gain {fifo_st} != expected {expected_gain}"
        );
        assert!(
            fifo_lt.abs() < 1e-9,
            "{shape}: expected $0 long-term gain within 365 days, got {fifo_lt}"
        );
        assert!(
            (hifo_st - expected_gain).abs() < 1e-4 && hifo_lt.abs() < 1e-9,
            "{shape}: single-lot HIFO must match FIFO short-term gain"
        );

        // Verify short-term tax rates (24%, 32%, 37%) apply exclusively to ST gain
        for st_rate in [24.0, 32.0, 37.0] {
            let (st_tax, lt_tax, total_tax) = netted_tax_dollars(fifo_st, fifo_lt, st_rate, 15.0);
            let expected_tax = expected_gain * (st_rate / 100.0);
            assert!(
                (st_tax - expected_tax).abs() < 1e-4 && lt_tax.abs() < 1e-9,
                "{shape}: ST tax mismatch at {st_rate}%: got st={st_tax}, lt={lt_tax}, total={total_tax}"
            );
        }
    }
}

#[test]
fn long_term_gains_at_366_plus_days_realize_exact_lt_dollars_and_zero_st_across_all_portfolios() {
    // 320 trading days (~448 calendar days):
    // Ramp steadily from $100 -> $210 over days 0..275 (> 366 calendar days), then pull back so
    // 5d MA crosses below 20d MA strictly after the 1-year holding threshold.
    let dates = trading_dates("2022-01-03", 320);
    let mut prices = Vec::with_capacity(dates.len());
    for i in 0..dates.len() {
        let p = if i <= 275 {
            100.0 + 0.4 * (i as f64) // 100 -> 210
        } else {
            210.0 - 1.5 * ((i - 275) as f64) // 210 -> 144
        };
        prices.push(p);
    }

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &prices)),
        ("BBB", bars_from_prices(&dates, &prices)),
        ("CCC", bars_from_prices(&dates, &prices)),
        ("DDD", bars_from_prices(&dates, &prices)),
    ]);

    let trend = Strategy::TrendFollowing {
        name: "Trend 5/20 Daily".to_string(),
        fast_lookback_days: 5,
        slow_lookback_days: 20,
        check_frequency: TrendRebalanceFreq::Daily,
        cash_ticker: None,
    };

    for (shape, portfolio) in portfolio_matrix(&[trend]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        assert_eq!(
            resp.portfolio.rebalance_events.len(),
            2,
            "{shape}: expected dual-window 50% + 50% post-1yr exit events"
        );
        let exit_idx_1 = dates
            .iter()
            .position(|d| d == &resp.portfolio.rebalance_events[0].date)
            .expect("exit 1 date in calendar");
        let exit_idx_2 = dates
            .iter()
            .position(|d| d == &resp.portfolio.rebalance_events[1].date)
            .expect("exit 2 date in calendar");
        let expected_gain = 5_000.0 * (prices[exit_idx_1] / 100.0 - 1.0)
            + 5_000.0 * (prices[exit_idx_2] / 100.0 - 1.0);

        let (fifo_st, fifo_lt, hifo_st, hifo_lt) = sum_realized_gains(&resp);
        assert!(
            fifo_st.abs() < 1e-9,
            "{shape}: expected $0 short-term gain after 366+ days, got {fifo_st}"
        );
        assert!(
            (fifo_lt - expected_gain).abs() < 1e-4,
            "{shape}: FIFO long-term gain {fifo_lt} != expected {expected_gain}"
        );
        assert!(
            hifo_st.abs() < 1e-9 && (hifo_lt - expected_gain).abs() < 1e-4,
            "{shape}: single-lot HIFO must match FIFO long-term gain"
        );

        // Verify long-term tax rates (0%, 15%, 20%) apply exclusively to LT gain
        for lt_rate in [0.0, 15.0, 20.0] {
            let (st_tax, lt_tax, total_tax) = netted_tax_dollars(fifo_st, fifo_lt, 32.0, lt_rate);
            let expected_tax = expected_gain * (lt_rate / 100.0);
            assert!(
                st_tax.abs() < 1e-9 && (lt_tax - expected_tax).abs() < 1e-4,
                "{shape}: LT tax mismatch at {lt_rate}%: got st={st_tax}, lt={lt_tax}, total={total_tax}"
            );
        }
    }
}

#[test]
fn mixed_age_lots_from_lump_sum_and_dca_split_st_and_lt_correctly_under_fifo_and_hifo() {
    // 320 trading days (~15 months):
    // Strong uptrend in AAA ($100 -> $484) while BBB stays flat ($100), plus monthly $100 DCA
    // contributions creating newer high-basis (<365d) lots alongside the >365d initial lot.
    // A 3% drift-band rebalance triggers partial sells of AAA across both <1yr and >1yr windows.
    let dates = trading_dates("2022-01-03", 320);
    let aaa: Vec<f64> = (0..dates.len()).map(|i| 100.0 + 1.2 * (i as f64)).collect();
    let bbb = vec![100.0; dates.len()];
    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
    ]);

    let portfolio = Portfolio {
        name: "Mixed Lots 50/50".to_string(),
        slices: vec![ticker_slice("AAA", 50.0), ticker_slice("BBB", 50.0)],
        strategies: vec![
            Strategy::Dca {
                name: "DCA +$100 Monthly".to_string(),
                direction: CashFlowDirection::Contribute,
                amount: 100.0,
                frequency: DcaFrequency::Monthly,
            },
            Strategy::DriftBandRebalance {
                name: "Drift Band ±3%".to_string(),
                threshold_pct: 3.0,
            },
        ],
    };

    let resp = run_bt(
        portfolio,
        &md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let (fifo_st, fifo_lt, hifo_st, hifo_lt) = sum_realized_gains(&resp);

    // FIFO burns through the initial $100 lot first (producing ST gains early and LT gains after >365d)
    assert!(
        fifo_st > 0.0,
        "expected positive FIFO short-term gains before 1yr"
    );
    assert!(
        fifo_lt > 0.0,
        "expected positive FIFO long-term gains after 1yr"
    );

    // On a monotonically rising market with DCA lots at higher prices, HIFO sells the newest,
    // highest-cost lots first -> strictly lower total realized gain than FIFO.
    let fifo_total = fifo_st + fifo_lt;
    let hifo_total = hifo_st + hifo_lt;
    assert!(
        hifo_total < fifo_total,
        "HIFO total gain ({hifo_total:.2}) should be strictly less than FIFO ({fifo_total:.2}) on rising DCA lots"
    );
}

#[test]
fn hifo_never_realizes_more_gain_than_fifo_on_rising_prices_and_losses_offset_gains() {
    // Rising AAA (100 -> 200) + dipping then recovering BBB so sells occur at both gains and losses.
    let dates = trading_dates("2022-01-03", 280);
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.35 * (i as f64))
        .collect();
    let bbb: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.05 * (i as f64))
        .collect();
    let ccc: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.20 * (i as f64))
        .collect();
    let ddd: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.12 * (i as f64))
        .collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    let strategies = vec![
        Strategy::Dca {
            name: "DCA +$250 Monthly".to_string(),
            direction: CashFlowDirection::Contribute,
            amount: 250.0,
            frequency: DcaFrequency::Monthly,
        },
        Strategy::DriftBandRebalance {
            name: "Drift Band ±4%".to_string(),
            threshold_pct: 4.0,
        },
    ];

    for (shape, portfolio) in common::multi_asset_matrix(&strategies) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 0.0 },
        );
        let (fifo_st, fifo_lt, hifo_st, hifo_lt) = sum_realized_gains(&resp);
        assert!(
            (hifo_st + hifo_lt) <= (fifo_st + fifo_lt) + 1e-4,
            "{shape}: HIFO realized gain ({:.2}) exceeded FIFO ({:.2}) on rising prices",
            hifo_st + hifo_lt,
            fifo_st + fifo_lt
        );
    }

    // Now test realizing a loss: buy at $100, drop to $70, exit via TrendFollowing -> negative ST gain, $0 tax
    let loss_dates = trading_dates("2023-01-02", 80);
    let loss_prices: Vec<f64> = (0..loss_dates.len())
        .map(|i| 100.0 - 0.4 * (i as f64))
        .collect();
    let loss_md = market_data_from(vec![("AAA", bars_from_prices(&loss_dates, &loss_prices))]);
    let loss_portfolio = Portfolio {
        name: "Loss Harvest".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: vec![Strategy::TrendFollowing {
            name: "Trend 5/20 Daily".to_string(),
            fast_lookback_days: 5,
            slow_lookback_days: 20,
            check_frequency: TrendRebalanceFreq::Daily,
            cash_ticker: None,
        }],
    };
    let loss_resp = run_bt(
        loss_portfolio,
        &loss_md,
        10_000.0,
        RiskFreeRate::Fixed { rate_pct: 0.0 },
    );
    let (loss_st, loss_lt, _, _) = sum_realized_gains(&loss_resp);
    assert!(
        loss_st < 0.0,
        "expected realized short-term loss, got {loss_st}"
    );
    assert!(loss_lt.abs() < 1e-9);
    // Netting a realized ST loss against a hypothetical $500 LT gain reduces tax cleanly
    let (st_tax, lt_tax, total_tax) = netted_tax_dollars(loss_st, 500.0, 32.0, 15.0);
    let expected_lt_tax = (500.0 + loss_st).max(0.0) * 0.15;
    assert!(st_tax.abs() < 1e-9);
    assert!((lt_tax - expected_lt_tax).abs() < 1e-6);
    assert!((total_tax - expected_lt_tax).abs() < 1e-6);
}

#[test]
fn buy_and_hold_without_sales_realizes_zero_taxes_across_all_portfolios() {
    let dates = trading_dates("2022-01-03", 300);
    let aaa: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.5 * (i as f64) + 8.0 * ((i as f64) * 0.1).sin())
        .collect();
    let bbb: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.1 * (i as f64) + 3.0 * ((i as f64) * 0.07).cos())
        .collect();
    let ccc: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 + 0.25 * (i as f64))
        .collect();
    let ddd: Vec<f64> = (0..dates.len())
        .map(|i| 100.0 - 0.05 * (i as f64))
        .collect();

    let md = market_data_from(vec![
        ("AAA", bars_from_prices(&dates, &aaa)),
        ("BBB", bars_from_prices(&dates, &bbb)),
        ("CCC", bars_from_prices(&dates, &ccc)),
        ("DDD", bars_from_prices(&dates, &ddd)),
    ]);

    for (shape, portfolio) in portfolio_matrix(&[]) {
        let resp = run_bt(
            portfolio,
            &md,
            10_000.0,
            RiskFreeRate::Fixed { rate_pct: 4.0 },
        );
        assert_eq!(
            resp.portfolio.rebalance_count, 0,
            "{shape}: unexpected rebalance"
        );
        assert!(
            resp.portfolio.realized_gains.is_empty(),
            "{shape}: buy-and-hold must realize $0 gains"
        );
    }
}
