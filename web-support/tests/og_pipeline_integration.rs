use backtester_core::backtest::{RiskFreeSchedule, run_portfolio_backtest};
use backtester_core::market_data::MarketData;
use backtester_core::models::{BacktestRequest, DailyBar};
use backtester_web::og_chart::{OG_HEIGHT, OG_WIDTH, build_og_chart};
use backtester_web::share::ChartQuery;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use miniz_oxide::deflate::compress_to_vec;
use std::collections::HashMap;

fn make_bars(start_year: i32, count: usize, daily_growth: f64) -> Vec<DailyBar> {
    let mut out = Vec::with_capacity(count);
    let mut month = 1u32;
    let mut day = 2u32;
    let mut year = start_year;
    for i in 0..count {
        let price = 100.0 * daily_growth.powi(i as i32);
        out.push(DailyBar {
            date: format!("{year:04}-{month:02}-{day:02}"),
            close: price,
            adj_close: price,
        });
        day += 1;
        if day > 28 {
            day = 1;
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
    }
    out
}

#[test]
fn share_query_parses_nested_portfolios_with_strategies_runs_backtest_and_renders_valid_og_png() {
    let mut map = HashMap::new();
    map.insert("SPY".to_string(), make_bars(2023, 120, 1.0012));
    map.insert("GLD".to_string(), make_bars(2023, 120, 1.0007));
    map.insert("BND".to_string(), make_bars(2023, 120, 1.0002));
    map.insert("VT".to_string(), make_bars(2023, 120, 1.0010));
    let md = MarketData::from_bars(map);

    let envelope = serde_json::json!({
        "v": 1,
        "b": ["VT"],
        "c": [{
            "n": "Nested Shared Mix",
            "c": 10000.0,
            "f": 4.0,
            "p": {
                "name": "Nested Shared Mix",
                "slices": [
                    {
                        "kind": "portfolio",
                        "weight": 70.0,
                        "portfolio": {
                            "name": "Equity Core",
                            "slices": [
                                { "kind": "ticker", "symbol": "SPY", "weight": 80.0 },
                                { "kind": "ticker", "symbol": "GLD", "weight": 20.0 }
                            ],
                            "strategies": [{
                                "kind": "drift_band_rebalance",
                                "name": "Drift Band ±3%",
                                "threshold_pct": 3.0
                            }]
                        }
                    },
                    { "kind": "ticker", "symbol": "BND", "weight": 30.0 }
                ],
                "strategies": []
            },
            "o": [{
                "kind": "time_based_rebalance",
                "name": "Rebalance Quarterly",
                "schedule": { "mode": "calendar", "cadence": "quarterly" }
            }]
        }]
    });
    let json_bytes = serde_json::to_vec(&envelope).expect("serialize envelope");
    let deflated = compress_to_vec(&json_bytes, 6);
    let raw_query = format!("d={}", URL_SAFE_NO_PAD.encode(deflated));

    let query = ChartQuery::parse_strict(&raw_query).expect("strict share query parse");
    assert_eq!(query.built_in_benchmarks, vec!["VT"]);
    assert_eq!(query.custom_backtests.len(), 1);
    let decoded = &query.custom_backtests[0];
    assert_eq!(decoded.portfolio.name, "Nested Shared Mix");

    let req_tickers = query.required_tickers(20).expect("required tickers");
    for expected in ["VT", "SPY", "GLD", "BND"] {
        assert!(
            req_tickers.iter().any(|t| t == expected),
            "missing {expected} from required_tickers: {req_tickers:?}"
        );
    }

    let req = BacktestRequest {
        portfolio: decoded.portfolio.clone(),
        initial_capital: decoded.initial_capital,
        risk_free_rate: decoded.risk_free_rate,
        align_to_benchmarks: true,
        include_benchmarks: false,
        start_date: None,
        end_date: None,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let rf = RiskFreeSchedule::from_rate(req.risk_free_rate, None);
    let direct_resp =
        run_portfolio_backtest(&req, decoded.portfolio.clone(), rf, &md).expect("backtest");
    assert!(direct_resp.portfolio.metrics.final_value > 10_000.0);

    let png = build_og_chart(&query, &md).expect("OG chart PNG render");
    assert!(png.len() > 500);
    assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    assert_eq!((width, height), (OG_WIDTH, OG_HEIGHT));
}

fn og_png_for(extra: serde_json::Value, md: &MarketData) -> Vec<u8> {
    let mut envelope = serde_json::json!({
        "v": 1,
        "c": [{
            "n": "Quarterly Mix",
            "a": [["SPY", 60.0], ["GLD", 40.0]],
            "f": 4.0,
            "o": [{
                "kind": "time_based_rebalance",
                "name": "Rebalance Quarterly",
                "schedule": { "mode": "calendar", "cadence": "quarterly" }
            }]
        }]
    });
    envelope
        .as_object_mut()
        .expect("envelope object")
        .extend(extra.as_object().expect("extra object").clone());
    let deflated = compress_to_vec(&serde_json::to_vec(&envelope).expect("serialize"), 6);
    let query = ChartQuery::parse_strict(&format!("d={}", URL_SAFE_NO_PAD.encode(deflated)))
        .expect("strict share query parse");
    build_og_chart(&query, md).expect("OG chart PNG render")
}

#[test]
fn active_strategy_filter_adds_rebalance_pins_to_the_preview_image() {
    let mut map = HashMap::new();
    map.insert("SPY".to_string(), make_bars(2020, 600, 1.0012));
    map.insert("GLD".to_string(), make_bars(2020, 600, 1.0004));
    let md = MarketData::from_bars(map);

    let plain = og_png_for(serde_json::json!({}), &md);
    let filtered = og_png_for(serde_json::json!({ "sf": "Rebalance Quarterly" }), &md);
    let unknown = og_png_for(serde_json::json!({ "sf": "No Such Strategy" }), &md);

    assert_ne!(
        plain, filtered,
        "a matching strategy filter must change the image"
    );
    assert_eq!(
        plain, unknown,
        "a filter matching no events must not alter the image"
    );
}
