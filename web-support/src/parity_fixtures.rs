//! Generates and verifies `core/tests/fixtures/parity_vectors.json` directly from the Rust
//! reference implementations in `backtester-core` and `backtester-web`.
//!
//! Consumed by `frontend/src/lib/parity.test.ts` so any drift between Rust and TypeScript in
//! quant metrics, XIRR, IRS tax netting, ticker/on-chain parsing, or `?d=` share URL decoding
//! fails CI automatically.
//!
//! Regenerate with: `UPDATE_PARITY_FIXTURES=1 cargo test -p backtester-web parity_fixtures`

use crate::share::{ChartQuery, ChartScale};
use backtester_core::backtest::{annualized_dividend_yield, compute_metrics_with_rf, compute_xirr};
use backtester_core::models::{PerformanceMetrics, RiskFreeRate};
use backtester_core::onchain::parse_onchain_input;
use backtester_core::portfolio::{Trade, TradeSide};
use backtester_core::tax::{AnnualTaxTracker, LotMethod, TaxDragConfig};
use backtester_core::yahoo_parse::normalize_ticker;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::NaiveDate;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize)]
struct ParityFixtures {
    quant_metrics: Vec<QuantMetricsCase>,
    xirr: Vec<XirrCase>,
    tax_netting: Vec<TaxNettingCase>,
    tickers: Vec<TickerCase>,
    share_urls: Vec<ShareUrlCase>,
}

#[derive(Serialize)]
struct QuantMetricsCase {
    name: String,
    dates: Vec<String>,
    values: Vec<f64>,
    daily_rf_pcts: Vec<f64>,
    daily_div_yields: Vec<f64>,
    expected_metrics: PerformanceMetrics,
    expected_drawdowns: Vec<f64>,
}

#[derive(Serialize)]
struct XirrCase {
    name: String,
    cashflows: Vec<(String, f64)>,
    end_date: String,
    ending_value: f64,
    expected_xirr: Option<f64>,
}

#[derive(Serialize)]
struct TaxNettingCase {
    name: String,
    short_term_gain: f64,
    long_term_gain: f64,
    short_term_rate_pct: f64,
    long_term_rate_pct: f64,
    expected_estimated_tax: f64,
}

#[derive(Serialize)]
struct TickerCase {
    input: String,
    expected_valid: bool,
    expected_normalized: Option<String>,
    expected_onchain_network: Option<String>,
    expected_onchain_address: Option<String>,
}

#[derive(Serialize)]
struct ShareUrlPortfolioExpectation {
    name: String,
    display_name: String,
    initial_capital: f64,
    risk_free_rate: RiskFreeRate,
    leaf_tickers: Vec<String>,
}

#[derive(Serialize)]
struct ShareUrlCase {
    name: String,
    search: String,
    expected_benchmarks: Vec<String>,
    expected_scale: String,
    expected_start_date: Option<String>,
    expected_end_date: Option<String>,
    expected_portfolios: Vec<ShareUrlPortfolioExpectation>,
}

fn build_quant_case(
    name: &str,
    dates: &[&str],
    values: &[f64],
    daily_rf_pcts: &[f64],
    daily_div_yields: &[f64],
) -> QuantMetricsCase {
    let date_strings: Vec<String> = dates.iter().map(|d| (*d).to_string()).collect();
    let mut output =
        compute_metrics_with_rf(&date_strings, values, daily_rf_pcts).expect("valid quant case");
    output.metrics.dividend_yield = annualized_dividend_yield(&date_strings, daily_div_yields);
    QuantMetricsCase {
        name: name.to_string(),
        dates: date_strings,
        values: values.to_vec(),
        daily_rf_pcts: daily_rf_pcts.to_vec(),
        daily_div_yields: daily_div_yields.to_vec(),
        expected_metrics: output.metrics,
        expected_drawdowns: output.drawdowns,
    }
}

fn build_xirr_case(
    name: &str,
    cashflows: &[(&str, f64)],
    end_date: &str,
    ending_value: f64,
) -> XirrCase {
    XirrCase {
        name: name.to_string(),
        cashflows: cashflows
            .iter()
            .map(|(d, amt)| ((*d).to_string(), *amt))
            .collect(),
        end_date: end_date.to_string(),
        ending_value,
        expected_xirr: compute_xirr(cashflows, end_date, ending_value),
    }
}

/// Computes single-year IRS cross-bucket netted tax through Rust's real `TaxDragTracker`
/// by executing one long-term and one short-term sell in 2024 and settling on 2025-04-15.
fn build_tax_netting_case(
    name: &str,
    short_term_gain: f64,
    long_term_gain: f64,
    short_term_rate_pct: f64,
    long_term_rate_pct: f64,
) -> TaxNettingCase {
    let start_date = NaiveDate::from_ymd_opt(2022, 1, 3).expect("valid start");
    let st_buy_date = NaiveDate::from_ymd_opt(2024, 3, 1).expect("valid st buy");
    let sell_date = NaiveDate::from_ymd_opt(2024, 6, 3).expect("valid sell");
    let settle_date = NaiveDate::from_ymd_opt(2025, 4, 15).expect("valid settle");

    let initial_shares = BTreeMap::from([("LT".to_string(), 100.0)]);
    let initial_prices = BTreeMap::from([("LT".to_string(), 100.0)]);

    let mut tracker = AnnualTaxTracker::new(
        TaxDragConfig {
            name: "Tax Parity".to_string(),
            lot_method: LotMethod::Fifo,
            short_term_rate_pct,
            long_term_rate_pct,
            dividend_rate_pct: 0.0,
        },
        start_date,
        &initial_shares,
        &initial_prices,
    );

    tracker.record_trades(
        st_buy_date,
        &[Trade {
            ticker: "ST".to_string(),
            side: TradeSide::Buy,
            shares: 100.0,
            dollar_amount: 10_000.0,
            price: 100.0,
        }],
    );

    let lt_sell_price = 100.0 + long_term_gain / 100.0;
    let st_sell_price = 100.0 + short_term_gain / 100.0;
    tracker.record_trades(
        sell_date,
        &[
            Trade {
                ticker: "LT".to_string(),
                side: TradeSide::Sell,
                shares: 100.0,
                dollar_amount: 100.0 * lt_sell_price,
                price: lt_sell_price,
            },
            Trade {
                ticker: "ST".to_string(),
                side: TradeSide::Sell,
                shares: 100.0,
                dollar_amount: 100.0 * st_sell_price,
                price: st_sell_price,
            },
        ],
    );

    let bill = tracker.settle_due_tax(settle_date);
    TaxNettingCase {
        name: name.to_string(),
        short_term_gain,
        long_term_gain,
        short_term_rate_pct,
        long_term_rate_pct,
        expected_estimated_tax: bill.map_or(0.0, |b| b.total_tax),
    }
}

fn build_ticker_case(input: &str) -> TickerCase {
    let normalized = normalize_ticker(input).ok();
    let onchain = parse_onchain_input(input).and_then(Result::ok);
    TickerCase {
        input: input.to_string(),
        expected_valid: normalized.is_some(),
        expected_normalized: normalized,
        expected_onchain_network: onchain
            .as_ref()
            .map(|a| a.network.canonical_slug().to_string()),
        expected_onchain_address: onchain.map(|a| a.address),
    }
}

fn build_share_url_case(name: &str, compact_json: &str) -> ShareUrlCase {
    let deflated = miniz_oxide::deflate::compress_to_vec(compact_json.as_bytes(), 9);
    let encoded = URL_SAFE_NO_PAD.encode(&deflated);
    let search = format!("?d={encoded}");
    let parsed = ChartQuery::parse(&search);

    ShareUrlCase {
        name: name.to_string(),
        search,
        expected_benchmarks: parsed.built_in_benchmarks,
        expected_scale: match parsed.scale {
            ChartScale::Linear => "linear".to_string(),
            ChartScale::Log => "log".to_string(),
        },
        expected_start_date: parsed.start_date,
        expected_end_date: parsed.end_date,
        expected_portfolios: parsed
            .custom_backtests
            .into_iter()
            .map(|bt| ShareUrlPortfolioExpectation {
                name: bt.portfolio.name.clone(),
                display_name: bt.display_name,
                initial_capital: bt.initial_capital,
                risk_free_rate: bt.risk_free_rate,
                leaf_tickers: bt.portfolio.leaf_tickers(),
            })
            .collect(),
    }
}

fn render_parity_fixtures() -> String {
    let fixtures = ParityFixtures {
        quant_metrics: vec![
            build_quant_case(
                "varying_rf_with_drawdown_and_dividends",
                &[
                    "2024-01-02",
                    "2024-02-01",
                    "2024-03-01",
                    "2024-04-01",
                    "2024-05-01",
                    "2024-06-03",
                    "2024-07-01",
                ],
                &[
                    10_000.0, 10_600.0, 9_800.0, 9_200.0, 10_100.0, 11_050.0, 11_420.0,
                ],
                &[5.2, 5.1, 5.0, 4.9, 4.8, 4.7, 4.6],
                &[0.0, 0.0, 0.0045, 0.0, 0.0, 0.0052, 0.0],
            ),
            build_quant_case(
                "fixed_rf_choppy_curve",
                &[
                    "2023-01-03",
                    "2023-04-03",
                    "2023-07-03",
                    "2023-10-02",
                    "2024-01-02",
                ],
                &[10_000.0, 10_850.0, 10_400.0, 11_300.0, 12_150.0],
                &[4.25, 4.25, 4.25, 4.25, 4.25],
                &[0.0, 0.003, 0.003, 0.003, 0.003],
            ),
        ],
        xirr: vec![
            build_xirr_case(
                "dca_contributions_positive_return",
                &[
                    ("2024-01-02", 10_000.0),
                    ("2024-04-01", 1_000.0),
                    ("2024-07-01", 1_000.0),
                    ("2024-10-01", 1_000.0),
                ],
                "2025-01-02",
                14_650.0,
            ),
            build_xirr_case(
                "withdrawals_with_net_loss",
                &[("2024-01-02", 10_000.0), ("2024-07-01", -2_000.0)],
                "2025-01-02",
                6_500.0,
            ),
            build_xirr_case(
                "rebound_dca_high_return",
                &[
                    ("2024-01-02", 5_000.0),
                    ("2024-03-01", 5_000.0),
                    ("2024-06-03", 5_000.0),
                ],
                "2024-12-31",
                22_000.0,
            ),
        ],
        tax_netting: vec![
            build_tax_netting_case("both_positive_gains", 2_000.0, 3_000.0, 32.0, 15.0),
            build_tax_netting_case("st_loss_offsets_lt_gain", -1_200.0, 3_000.0, 32.0, 15.0),
            build_tax_netting_case("lt_loss_offsets_st_gain", 2_500.0, -1_000.0, 32.0, 15.0),
            build_tax_netting_case("net_loss_floors_tax_at_zero", -3_000.0, 1_500.0, 32.0, 15.0),
        ],
        tickers: vec![
            build_ticker_case(" spy "),
            build_ticker_case("BRK.B"),
            build_ticker_case("^IRX"),
            build_ticker_case("BTC-USD"),
            build_ticker_case("HYPE32196-USD"),
            build_ticker_case("IDX-SP500"),
            build_ticker_case(""),
            build_ticker_case("BAD TICKER!"),
            build_ticker_case("base:0x1234"),
            build_ticker_case("BASE:0x9D0E8F5B25384C7310CB8C6AE32C8FBEB645D083"),
            build_ticker_case("ethereum:0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"),
            build_ticker_case("poly:0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174"),
            build_ticker_case("bnb:0x55d398326f99059fF775485246999027B3197955"),
            build_ticker_case("rh:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"),
            build_ticker_case("sol:So11111111111111111111111111111111111111112"),
            build_ticker_case(
                "https://dexscreener.com/base/0x135bb6b7f4480cc698b0483182e780253db19f87",
            ),
            build_ticker_case(
                "https://www.geckoterminal.com/polygon_pos/pools/0x2791bca1f2de4661ed88a30c99a7a9449aa84174",
            ),
        ],
        share_urls: vec![
            build_share_url_case(
                "flat_native_and_overlay_log_scale",
                r#"{"v":1,"b":["SPY"],"c":[{"n":"Kai Wealth","a":[["JAAA",40],["GLDM",60]],"r":3,"o":[{"kind":"drift_band_rebalance","name":"Drift Band ±3%","threshold_pct":3}]},{"n":"Risk Parity Core","a":[["VT",60],["GLDM",40]],"ns":[{"kind":"risk_parity","name":"Risk Parity 63d Weekly","vol_lookback_days":63,"check_frequency":"weekly"}]}],"l":true,"s":"2022-01-01"}"#,
            ),
            build_share_url_case(
                "nested_portfolio_fixed_rf_with_date_bounds",
                r#"{"v":1,"b":["VT"],"c":[{"n":"Steady Stack","p":{"name":"Steady Stack","slices":[{"kind":"ticker","symbol":"GDE","weight":50},{"kind":"portfolio","weight":50,"portfolio":{"name":"Trend BTC","slices":[{"kind":"ticker","symbol":"IBIT","weight":100}],"strategies":[{"kind":"trend_following","name":"Trend 21/126d Weekly","fast_lookback_days":21,"slow_lookback_days":126,"check_frequency":"weekly"}]}}]},"c":25000,"f":4.5}],"s":"2020-01-01","e":"2025-12-31"}"#,
            ),
        ],
    };

    let mut json = serde_json::to_string_pretty(&fixtures).expect("serialize parity fixtures");
    json.push('\n');
    json
}

#[test]
fn parity_fixtures_stay_in_sync_with_rust_reference_implementations() {
    let expected = render_parity_fixtures();
    let target_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/fixtures/parity_vectors.json");

    if std::env::var_os("UPDATE_PARITY_FIXTURES").is_some() {
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent).expect("create core/tests/fixtures directory");
        }
        std::fs::write(&target_path, &expected).expect("write parity_vectors.json");
        return;
    }

    let actual = std::fs::read_to_string(&target_path).unwrap_or_else(|err| {
        panic!(
            "Failed to read {} ({err}). Run `UPDATE_PARITY_FIXTURES=1 cargo test -p backtester-web parity_fixtures`.",
            target_path.display()
        )
    });

    assert_eq!(
        actual, expected,
        "core/tests/fixtures/parity_vectors.json is out of sync with Rust reference implementations.\n\
         Regenerate with: UPDATE_PARITY_FIXTURES=1 cargo test -p backtester-web parity_fixtures"
    );
}
