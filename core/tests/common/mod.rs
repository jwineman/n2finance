#![allow(dead_code)]

use backtester_core::backtest::{
    RISK_FREE_RATE_TICKER, RiskFreeSchedule, run_portfolio_backtest, validate_portfolio_request,
};
use backtester_core::market_data::MarketData;
use backtester_core::models::{BacktestRequest, BacktestResponse, DailyBar, RiskFreeRate};
use backtester_core::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use backtester_core::strategy::Strategy;
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use std::collections::HashMap;

/// Generates `count` consecutive weekday (Mon–Fri) `YYYY-MM-DD` strings starting on or after `start`.
pub fn trading_dates(start: &str, count: usize) -> Vec<String> {
    let mut date = NaiveDate::parse_from_str(start, "%Y-%m-%d").expect("valid start date");
    let mut out = Vec::with_capacity(count);
    while out.len() < count {
        if !matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
            out.push(date.format("%Y-%m-%d").to_string());
        }
        date += Duration::days(1);
    }
    out
}

/// Builds daily bars with no dividend distributions (`close == adj_close`).
pub fn bars_from_prices(dates: &[String], prices: &[f64]) -> Vec<DailyBar> {
    assert_eq!(
        dates.len(),
        prices.len(),
        "dates and prices must match length"
    );
    dates
        .iter()
        .zip(prices.iter())
        .map(|(date, &price)| DailyBar {
            date: date.clone(),
            close: price,
            adj_close: price,
        })
        .collect()
}

/// Builds daily bars where each `(day_index, ex_div_yield)` distributes a dividend of yield `y`.
///
/// Mirrors Yahoo Finance's total-return adjustment: `adj_close / close` steps up by `1 / (1 - y)`
/// on each ex-dividend date while `close` tracks price-only return (ex-div drop baked into `close`
/// or flat `close` with higher `adj_close`).
pub fn bars_with_dividends(
    dates: &[String],
    adj_closes: &[f64],
    ex_div_events: &[(usize, f64)],
) -> Vec<DailyBar> {
    assert_eq!(
        dates.len(),
        adj_closes.len(),
        "dates and adj_closes must match length"
    );
    let events: HashMap<usize, f64> = ex_div_events.iter().copied().collect();
    // Multiplier m_t = adj_close_t / close_t starts at 1.0 and steps up by 1 / (1 - y) on ex-div.
    let mut multiplier = 1.0_f64;
    dates
        .iter()
        .zip(adj_closes.iter())
        .enumerate()
        .map(|(idx, (date, &adj))| {
            if let Some(&y) = events.get(&idx) {
                multiplier /= 1.0 - y;
            }
            DailyBar {
                date: date.clone(),
                close: adj / multiplier,
                adj_close: adj,
            }
        })
        .collect()
}

pub fn ticker_slice(symbol: &str, weight: f64) -> PortfolioSlice {
    PortfolioSlice {
        target: AllocationTarget::Ticker {
            symbol: symbol.to_string(),
        },
        weight,
    }
}

pub fn portfolio_slice(portfolio: Portfolio, weight: f64) -> PortfolioSlice {
    PortfolioSlice {
        target: AllocationTarget::Portfolio {
            portfolio: Box::new(portfolio),
        },
        weight,
    }
}

/// Shared 5-shape portfolio matrix used across integration suites so every strategy and tax
/// scenario is verified against flat, uneven, nested, and overlapping-ticker trees.
pub fn portfolio_matrix(strategies: &[Strategy]) -> Vec<(&'static str, Portfolio)> {
    let single = Portfolio {
        name: "Single Asset".to_string(),
        slices: vec![ticker_slice("AAA", 100.0)],
        strategies: strategies.to_vec(),
    };

    let two_asset = Portfolio {
        name: "Classic 60/40".to_string(),
        slices: vec![ticker_slice("AAA", 60.0), ticker_slice("BBB", 40.0)],
        strategies: strategies.to_vec(),
    };

    let four_asset = Portfolio {
        name: "Uneven 4-Asset".to_string(),
        slices: vec![
            ticker_slice("AAA", 45.0),
            ticker_slice("BBB", 25.0),
            ticker_slice("CCC", 20.0),
            ticker_slice("DDD", 10.0),
        ],
        strategies: strategies.to_vec(),
    };

    let nested_two_level = Portfolio {
        name: "Nested Core + Alt".to_string(),
        slices: vec![
            portfolio_slice(
                Portfolio {
                    name: "Core Sleeve".to_string(),
                    slices: vec![ticker_slice("AAA", 60.0), ticker_slice("BBB", 40.0)],
                    strategies: vec![],
                },
                70.0,
            ),
            portfolio_slice(
                Portfolio {
                    name: "Alt Sleeve".to_string(),
                    slices: vec![ticker_slice("CCC", 50.0), ticker_slice("DDD", 50.0)],
                    strategies: vec![],
                },
                30.0,
            ),
        ],
        strategies: strategies.to_vec(),
    };

    let nested_overlapping = Portfolio {
        name: "Nested Overlapping Tickers".to_string(),
        slices: vec![
            portfolio_slice(
                Portfolio {
                    name: "Sleeve 1".to_string(),
                    slices: vec![ticker_slice("AAA", 60.0), ticker_slice("BBB", 40.0)],
                    strategies: vec![],
                },
                50.0,
            ),
            portfolio_slice(
                Portfolio {
                    name: "Sleeve 2".to_string(),
                    slices: vec![ticker_slice("AAA", 40.0), ticker_slice("CCC", 60.0)],
                    strategies: vec![],
                },
                50.0,
            ),
        ],
        strategies: strategies.to_vec(),
    };

    vec![
        ("single_asset", single),
        ("two_asset_60_40", two_asset),
        ("four_asset_uneven", four_asset),
        ("nested_two_level", nested_two_level),
        ("nested_overlapping", nested_overlapping),
    ]
}

/// Multi-asset subset of `portfolio_matrix` (excludes single-asset for rebalancing/risk-parity).
pub fn multi_asset_matrix(strategies: &[Strategy]) -> Vec<(&'static str, Portfolio)> {
    portfolio_matrix(strategies)
        .into_iter()
        .filter(|(label, _)| *label != "single_asset")
        .collect()
}

/// Runs a backtest through the public request validation and simulation pipeline.
pub fn run_bt(
    portfolio: Portfolio,
    market_data: &MarketData,
    initial_capital: f64,
    risk_free_rate: RiskFreeRate,
) -> BacktestResponse {
    run_bt_with_options(
        portfolio,
        market_data,
        initial_capital,
        risk_free_rate,
        false,
        false,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_bt_with_options(
    portfolio: Portfolio,
    market_data: &MarketData,
    initial_capital: f64,
    risk_free_rate: RiskFreeRate,
    align_to_benchmarks: bool,
    include_benchmarks: bool,
    start_date: Option<String>,
    end_date: Option<String>,
) -> BacktestResponse {
    let req = BacktestRequest {
        portfolio,
        initial_capital,
        risk_free_rate,
        align_to_benchmarks,
        include_benchmarks,
        start_date,
        end_date,
        price_feeds: std::collections::BTreeMap::new(),
    };
    let validated = validate_portfolio_request(&req).expect("request must validate");
    let rf_schedule =
        RiskFreeSchedule::from_rate(req.risk_free_rate, market_data.bars(RISK_FREE_RATE_TICKER));
    run_portfolio_backtest(&req, validated, rf_schedule, market_data)
        .expect("backtest must succeed")
}

/// Builds a `MarketData` from `(ticker, bars)` slices.
pub fn market_data_from(entries: Vec<(&str, Vec<DailyBar>)>) -> MarketData {
    let map: HashMap<String, Vec<DailyBar>> = entries
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    MarketData::from_bars(map)
}

/// Computes IRS-netted estimated tax dollars from `(short_term, long_term)` realized gains and rates.
pub fn netted_tax_dollars(
    short_term: f64,
    long_term: f64,
    st_rate_pct: f64,
    lt_rate_pct: f64,
) -> (f64, f64, f64) {
    let (taxable_st, taxable_lt) = if short_term >= 0.0 && long_term >= 0.0 {
        (short_term, long_term)
    } else if short_term < 0.0 && long_term > 0.0 {
        (0.0, (long_term + short_term).max(0.0))
    } else if long_term < 0.0 && short_term > 0.0 {
        ((short_term + long_term).max(0.0), 0.0)
    } else {
        (0.0, 0.0)
    };
    let st_tax = taxable_st * (st_rate_pct / 100.0);
    let lt_tax = taxable_lt * (lt_rate_pct / 100.0);
    (st_tax, lt_tax, st_tax + lt_tax)
}
