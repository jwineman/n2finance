//! Portfolio allocation validation, interned daily rebalancing simulation, performance metrics,
//! and risk-free rate schedules.

mod metrics;
mod risk_free;
#[cfg(test)]
mod tests;

pub use metrics::{
    MetricsOutput, annualized_dividend_yield, compute_metrics_with_rf, compute_xirr,
    extract_daily_dividend_yields,
};
pub use risk_free::{DEFAULT_FALLBACK_RF_PCT, RISK_FREE_RATE_TICKER, RiskFreeSchedule};

use crate::catalog::AssetCatalog;
use crate::error::BacktestError;
use crate::market_data::MarketData;
use crate::models::{
    AllocationInput, BacktestPoint, BacktestRequest, BacktestResponse, BenchmarkPoint,
    BenchmarkResult, DailyBar, DcaSummary, PerformanceMetrics, PortfolioResult, RebalanceEvent,
    RiskFreeRate, StrategyTelemetryPoint,
};
use crate::portfolio::{Account, DOLLAR_EPSILON, Portfolio, REPORTABLE_DOLLAR_EPSILON, Trade};
use crate::price_table::{PriceLookup, PriceTable};
use crate::strategy::{MarketContext, apply_strategies_recursive};
use crate::tax;
use chrono::NaiveDate;
use metrics::{compute_drawdown_series, compute_xirr_adjusted_sharpe};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub const MAX_PORTFOLIO_ALLOCATIONS: usize = 20;
pub const MIN_INITIAL_CAPITAL: f64 = 1.0;
pub const MAX_INITIAL_CAPITAL: f64 = 1e12;
pub const MIN_REBALANCE_THRESHOLD_PCT: f64 = 0.1;
/// Maximum serialized rebalance events retained per backtest (~15 years of weekly rebalancing),
/// keeping WASM heap and JSON response sizes strictly bounded.
pub const MAX_REBALANCE_EVENTS: usize = 800;
pub const MAX_TELEMETRY_POINTS: usize = 600;
/// Standard number of stock-market trading days in a calendar year, used to convert daily
/// interest rates and daily volatility into annual numbers.
pub(crate) const TRADING_DAYS_PER_YEAR: f64 = 252.0;
/// Minimum daily dividend yield (0.001%, or 1 part in 100,000) required to count as a real payout.
///
/// Yahoo Finance's rounded daily prices occasionally wiggle by tiny fractions; ignoring anything
/// below this cutoff prevents fake micro-dividends on normal non-dividend days.
const MIN_DAILY_DIVIDEND_YIELD: f64 = 1e-5;
/// Smallest change in trend exposure (0.0001%) that counts as a real shift when compressing
/// telemetry points for the chart.
const TELEMETRY_CHANGE_EPSILON: f64 = 1e-6;
/// Relative dollar accuracy target (0.00001% of ending value) for the XIRR return solver —
/// once our guessed return matches the ending portfolio value this closely, we stop searching.
const XIRR_RELATIVE_TOLERANCE: f64 = 1e-7;
/// Smallest bracket width (0.00000001% annualized return) for the XIRR solver — once the low
/// and high guesses are this close together, we have pinned down the exact return.
const XIRR_BRACKET_EPSILON: f64 = 1e-10;

fn parse_optional_date(
    raw: Option<&str>,
    field: &'static str,
) -> Result<Option<NaiveDate>, BacktestError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| BacktestError::InvalidDate {
            field,
            value: String::new(),
        })
}

/// Validates shared scalar bounds and date filters on a [`BacktestRequest`].
fn validate_request_bounds(req: &BacktestRequest) -> Result<(), BacktestError> {
    if !req.initial_capital.is_finite()
        || req.initial_capital < MIN_INITIAL_CAPITAL
        || req.initial_capital > MAX_INITIAL_CAPITAL
    {
        return Err(BacktestError::Validation(
            "Initial capital must be between $1 and $1T.".to_string(),
        ));
    }
    if let RiskFreeRate::Fixed { rate_pct } = req.risk_free_rate
        && (!rate_pct.is_finite() || !(-20.0..=50.0).contains(&rate_pct))
    {
        return Err(BacktestError::Validation(
            "Risk-free rate must be between -20% and 50%.".to_string(),
        ));
    }

    let parsed_start = parse_optional_date(req.start_date.as_deref(), "start_date")?;
    let parsed_end = parse_optional_date(req.end_date.as_deref(), "end_date")?;
    if let (Some(start), Some(end)) = (parsed_start, parsed_end)
        && start > end
    {
        return Err(BacktestError::Validation(
            "start_date must be on or before end_date.".to_string(),
        ));
    }
    Ok(())
}

pub(super) fn parse_iso_date(value: &str, field: &'static str) -> Result<NaiveDate, BacktestError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| BacktestError::InvalidDate {
        field,
        value: value.to_string(),
    })
}

fn push_rebalance_event(
    rebalance_count: &mut usize,
    rebalanced_dates: &mut HashSet<String>,
    rebalance_events: &mut VecDeque<RebalanceEvent>,
    event: RebalanceEvent,
) {
    *rebalance_count += 1;
    rebalanced_dates.insert(event.date.clone());
    if rebalance_events.len() == MAX_REBALANCE_EVENTS {
        rebalance_events.pop_front();
    }
    rebalance_events.push_back(event);
}

fn push_telemetry_point(
    raw_telemetry: &mut Vec<StrategyTelemetryPoint>,
    point: StrategyTelemetryPoint,
) {
    raw_telemetry.push(point);
    // Keep WASM heap strictly bounded during multi-decade daily simulations.
    if raw_telemetry.len() >= MAX_TELEMETRY_POINTS * 2 {
        let taken = std::mem::take(raw_telemetry);
        *raw_telemetry = compact_strategy_telemetry(taken, MAX_TELEMETRY_POINTS);
    }
}

/// Validates a [`BacktestRequest`] (scalar bounds, dates, nested portfolio tree, and strategies).
///
/// # Errors
///
/// Returns [`BacktestError`] if bounds, dates, nested portfolios, or strategies are invalid.
pub fn validate_portfolio_request(req: &BacktestRequest) -> Result<Portfolio, BacktestError> {
    validate_request_bounds(req)?;
    req.portfolio.validate()
}

fn collect_strategy_metadata(spec: &Portfolio, out: &mut Vec<crate::models::StrategyMeta>) {
    for s in &spec.strategies {
        let meta = crate::models::StrategyMeta {
            name: s.name().to_string(),
            kind: s.kind(),
        };
        if !out.iter().any(|existing| existing.name == meta.name) {
            out.push(meta);
        }
    }
    for slice in &spec.slices {
        if let crate::portfolio::AllocationTarget::Portfolio { portfolio } = &slice.target {
            collect_strategy_metadata(portfolio, out);
        }
    }
}

/// Runs a full recursive portfolio backtest using [`AssetCatalog::default`].
///
/// # Errors
///
/// Returns [`BacktestError`] if required historical bars are missing or validation fails.
pub fn run_portfolio_backtest(
    req: &BacktestRequest,
    spec: Portfolio,
    rf_schedule: RiskFreeSchedule<'_>,
    market_data: &MarketData,
) -> Result<BacktestResponse, BacktestError> {
    let catalog = AssetCatalog::default();
    run_portfolio_backtest_with_catalog(req, spec, rf_schedule, market_data, &catalog)
}

/// Runs a full recursive portfolio backtest using an explicit [`AssetCatalog`] for benchmarks
/// and ETF expense ratios.
///
/// # Errors
///
/// Returns [`BacktestError`] if required historical bars are missing or validation fails.
pub fn run_portfolio_backtest_with_catalog(
    req: &BacktestRequest,
    spec: Portfolio,
    rf_schedule: RiskFreeSchedule<'_>,
    market_data: &MarketData,
    catalog: &AssetCatalog,
) -> Result<BacktestResponse, BacktestError> {
    let bars_by_ticker = &market_data.bars_by_ticker;
    let coverage_by_ticker = &market_data.coverage_by_ticker;
    let leaf_tickers = spec.leaf_tickers();
    if leaf_tickers.is_empty() {
        return Err(BacktestError::Validation(
            "Portfolio must reference at least one ticker.".to_string(),
        ));
    }

    let mut limiting_ticker = String::new();
    let mut youngest_start = String::new();
    let mut earliest_end: Option<String> = None;

    let mut price_maps: HashMap<&str, HashMap<&str, f64>> =
        HashMap::with_capacity(leaf_tickers.len());
    let mut portfolio_date_sets: Vec<HashSet<&str>> = Vec::with_capacity(leaf_tickers.len());
    let mut ticker_first_dates: Vec<&str> = Vec::with_capacity(leaf_tickers.len());

    for ticker in &leaf_tickers {
        let bars = bars_by_ticker.get(ticker).ok_or_else(|| {
            BacktestError::InsufficientData(format!("No price data loaded for '{ticker}'"))
        })?;
        let (Some(first_bar), Some(last_bar)) = (bars.first(), bars.last()) else {
            return Err(BacktestError::InsufficientData(format!(
                "Insufficient historical data for '{ticker}' (only {} daily bars).",
                bars.len()
            )));
        };
        if bars.len() < 2 {
            return Err(BacktestError::InsufficientData(format!(
                "Insufficient historical data for '{ticker}' (only {} daily bars).",
                bars.len()
            )));
        }

        let first = first_bar.date.as_str();
        let last = last_bar.date.as_str();
        if youngest_start.is_empty() || first > youngest_start.as_str() {
            youngest_start = first.to_string();
            limiting_ticker.clone_from(ticker);
        }
        match &earliest_end {
            None => earliest_end = Some(last.to_string()),
            Some(cur) if last < cur.as_str() => earliest_end = Some(last.to_string()),
            _ => {}
        }

        let mut map = HashMap::with_capacity(bars.len());
        let mut date_set = HashSet::with_capacity(bars.len());
        for bar in bars {
            let d = bar.date.as_str();
            map.insert(d, bar.adj_close);
            date_set.insert(d);
        }
        price_maps.insert(ticker.as_str(), map);
        portfolio_date_sets.push(date_set);
        ticker_first_dates.push(first);
    }

    let mut effective_start = youngest_start;
    if req.align_to_benchmarks && req.include_benchmarks {
        for bench in catalog.benchmarks() {
            if let Some(first) = bars_by_ticker.get(bench.ticker).and_then(|b| b.first())
                && first.date > effective_start
            {
                effective_start.clone_from(&first.date);
                limiting_ticker = bench.ticker.to_string();
            }
        }
    }

    if let Some(parsed) = parse_optional_date(req.start_date.as_deref(), "start_date")? {
        let normalized = parsed.format("%Y-%m-%d").to_string();
        if normalized.as_str() > effective_start.as_str() {
            effective_start = normalized;
        }
    }

    let mut effective_end = earliest_end.unwrap_or_default();
    if let Some(parsed) = parse_optional_date(req.end_date.as_deref(), "end_date")? {
        let normalized = parsed.format("%Y-%m-%d").to_string();
        if normalized.as_str() < effective_end.as_str() {
            effective_end = normalized;
        }
    }

    let mut common_dates: Vec<String> = portfolio_date_sets[0]
        .iter()
        .copied()
        .filter(|&d| {
            d >= effective_start.as_str()
                && d <= effective_end.as_str()
                && portfolio_date_sets[1..].iter().all(|set| set.contains(d))
        })
        .map(str::to_string)
        .collect();
    common_dates.sort();

    let (Some(actual_start), Some(actual_end)) =
        (common_dates.first().cloned(), common_dates.last().cloned())
    else {
        return Err(BacktestError::InsufficientData(format!(
            "Not enough overlapping trading days between {effective_start} and {effective_end} across the selected portfolio tickers."
        )));
    };
    if common_dates.len() < 2 {
        return Err(BacktestError::InsufficientData(format!(
            "Not enough overlapping trading days between {effective_start} and {effective_end} across the selected portfolio tickers."
        )));
    }

    let d0 = NaiveDate::parse_from_str(&actual_start, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "cached start_date",
            value: actual_start.clone(),
        }
    })?;
    let d1 = NaiveDate::parse_from_str(&actual_end, "%Y-%m-%d").map_err(|_| {
        BacktestError::InvalidDate {
            field: "cached end_date",
            value: actual_end.clone(),
        }
    })?;
    let years = ((d1 - d0).num_days().max(1) as f64) / 365.25;

    // Preserve pre-start trading dates (up to MAX_LOOKBACK_DAYS + 5) so strategies like Trend
    // Following, Risk Parity, and Volatility Targeting can warm up from real historical prices
    // even when a date filter or younger sibling ticker starts the simulation window later.
    let mut pre_candidates = std::collections::BTreeSet::new();
    for set in &portfolio_date_sets {
        for &d in set {
            if d < actual_start.as_str() {
                pre_candidates.insert(d);
            }
        }
    }
    let mut pre_dates: Vec<String> = pre_candidates
        .into_iter()
        .filter(|&d| {
            let mut active_count = 0usize;
            for (&first_d, set) in ticker_first_dates.iter().zip(portfolio_date_sets.iter()) {
                if first_d <= d {
                    active_count += 1;
                    if !set.contains(d) {
                        return false;
                    }
                }
            }
            active_count > 0
        })
        .map(str::to_string)
        .collect();
    let max_pre = crate::strategy::MAX_LOOKBACK_DAYS + 5;
    if pre_dates.len() > max_pre {
        pre_dates.drain(0..(pre_dates.len() - max_pre));
    }

    let sim_start_idx = pre_dates.len();
    let mut all_dates = Vec::with_capacity(sim_start_idx + common_dates.len());
    all_dates.extend(pre_dates);
    all_dates.extend(common_dates.iter().cloned());

    let common_date_set: HashSet<&str> = common_dates.iter().map(String::as_str).collect();
    let ticker_div_yields: HashMap<&str, HashMap<&str, f64>> = leaf_tickers
        .iter()
        .filter_map(|ticker| {
            let bars = bars_by_ticker.get(ticker.as_str())?;
            let yields = extract_daily_dividend_yields(
                bars.iter()
                    .filter(|b| common_date_set.contains(b.date.as_str())),
            );
            Some((ticker.as_str(), yields))
        })
        .collect();

    // Parse all alignment dates once into `NaiveDate` and intern every leaf ticker into a dense
    // `PriceTable` so the daily simulation loop runs with zero `BTreeMap<String, f64>` allocations
    // and zero per-day date string parsing.
    let all_naive_dates: Vec<NaiveDate> = all_dates
        .iter()
        .map(|d| parse_iso_date(d, "date"))
        .collect::<Result<Vec<_>, _>>()?;

    let mut table_entries: Vec<(String, Vec<f64>, Vec<f64>)> =
        Vec::with_capacity(leaf_tickers.len());
    for ticker in &leaf_tickers {
        let mut vec = Vec::with_capacity(all_dates.len());
        let mut val_vec = Vec::with_capacity(all_dates.len());
        let map = price_maps.get(ticker.as_str()).ok_or_else(|| {
            BacktestError::InsufficientData(format!("No price data loaded for '{ticker}'"))
        })?;
        let div_map = ticker_div_yields.get(ticker.as_str());
        let mut ex_div_factor = 1.0;
        for (idx, date) in all_dates.iter().enumerate() {
            if idx < sim_start_idx {
                vec.push(map.get(date.as_str()).copied().unwrap_or(f64::NAN));
                val_vec.push(f64::NAN);
            } else {
                let p =
                    map.get(date.as_str())
                        .copied()
                        .ok_or_else(|| BacktestError::MissingPrice {
                            ticker: ticker.clone(),
                            date: date.clone(),
                        })?;
                if idx > sim_start_idx
                    && let Some(&y) = div_map.and_then(|m| m.get(date.as_str()))
                    && y > 0.0
                    && y < 1.0
                {
                    ex_div_factor *= 1.0 - y;
                }
                vec.push(p);
                val_vec.push(p * ex_div_factor);
            }
        }
        table_entries.push((ticker.clone(), vec, val_vec));
    }

    let price_table = PriceTable::new(all_naive_dates, table_entries);
    let p0 = price_table.day_valuation_map(sim_start_idx);
    let mut portfolio = Account::from_portfolio_indexed(
        &spec,
        req.initial_capital,
        &price_table,
        sim_start_idx,
        &common_dates[0],
    )?;
    let initial_leaf_shares = portfolio.leaf_shares();
    let start_naive = price_table.dates()[sim_start_idx];
    let mut daily_trades: Vec<(String, NaiveDate, Vec<Trade>)> = Vec::new();
    let mut tax_tracker = portfolio
        .policies
        .tax_drag
        .clone()
        .map(|cfg| tax::AnnualTaxTracker::new(cfg, start_naive, &initial_leaf_shares, &p0));

    let daily_rf_pcts = rf_schedule.daily_rates_for_dates(&common_dates);
    let effective_rf_pct = if daily_rf_pcts.is_empty() {
        rf_schedule.fallback_pct()
    } else {
        daily_rf_pcts.iter().sum::<f64>() / (daily_rf_pcts.len() as f64)
    };

    let mut dollar_values: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut twr_values: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut portfolio_div_yields: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut net_invested_series: Vec<f64> = Vec::with_capacity(common_dates.len());
    let mut cash_flow_by_date: HashMap<String, f64> = HashMap::new();

    let mut total_contributed = 0.0;
    let mut total_withdrawn = 0.0;
    let mut running_net_invested = req.initial_capital;
    let mut dated_cashflows: Vec<(&str, f64)> =
        vec![(common_dates[0].as_str(), req.initial_capital)];

    let mut rebalance_count = 0usize;
    let mut rebalance_events: VecDeque<RebalanceEvent> = VecDeque::new();
    let mut rebalanced_dates = HashSet::new();
    let mut liquidated = false;
    let collect_telemetry = spec.has_telemetry_strategy();
    let collect_ticker_trend = spec.has_trend_strategy();
    let mut raw_telemetry: Vec<StrategyTelemetryPoint> = if collect_telemetry {
        Vec::with_capacity(common_dates.len().min(MAX_TELEMETRY_POINTS * 2))
    } else {
        Vec::new()
    };

    for (day_idx, date) in common_dates.iter().enumerate() {
        let full_idx = sim_start_idx + day_idx;
        let step_date = price_table.dates()[full_idx];
        let day_prices = price_table.day_valuation(full_idx);

        if liquidated {
            portfolio_div_yields.push(0.0);
            dollar_values.push(0.0);
            net_invested_series.push(running_net_invested);
            twr_values.push(0.0);
            if collect_telemetry {
                push_telemetry_point(
                    &mut raw_telemetry,
                    StrategyTelemetryPoint {
                        date: date.clone(),
                        gross_exposure_pct: 0.0,
                        trend_exposure: 0.0,
                        ticker_trend_exposure: BTreeMap::new(),
                        weights: BTreeMap::new(),
                    },
                );
            }
            continue;
        }

        let port_div_yield = if day_idx > 0
            && ticker_div_yields
                .values()
                .any(|m| m.contains_key(date.as_str()))
        {
            let prev_prices = price_table.day_valuation(full_idx - 1);
            let prev_date = &common_dates[day_idx - 1];
            let prev_equity = portfolio.total_value(&prev_prices, prev_date)?;
            if prev_equity > DOLLAR_EPSILON {
                portfolio
                    .leaf_shares()
                    .iter()
                    .filter_map(|(ticker, &shares)| {
                        let div_y = ticker_div_yields.get(ticker.as_str())?.get(date.as_str())?;
                        let prev_p = prev_prices.price_for(None, ticker)?;
                        Some(((shares * prev_p) / prev_equity) * div_y)
                    })
                    .sum::<f64>()
                    .max(0.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        portfolio_div_yields.push(port_div_yield);

        if day_idx > 0 {
            let overnight_rf_pct = daily_rf_pcts[day_idx - 1];
            let daily_rf = (overnight_rf_pct / 100.0) / TRADING_DAYS_PER_YEAR;
            portfolio = portfolio.accrue_cash(daily_rf);

            // Margin wipeout: if leveraged net equity hits <= $0, liquidate all positions to $0
            // cash (0 shares, $0 debt) and stay at $0 for all remaining days.
            if portfolio.total_cash() < -DOLLAR_EPSILON
                && portfolio.total_value(&day_prices, date)? <= DOLLAR_EPSILON
            {
                liquidated = true;
                let before_shares = portfolio.leaf_shares();
                portfolio = portfolio.liquidate_to_zero();
                let trades = Account::diff_trades_from_shares(
                    &before_shares,
                    &portfolio,
                    &day_prices,
                    date,
                )?;
                if !trades.is_empty() {
                    push_rebalance_event(
                        &mut rebalance_count,
                        &mut rebalanced_dates,
                        &mut rebalance_events,
                        RebalanceEvent {
                            date: date.clone(),
                            portfolio_value: 0.0,
                            triggers: vec![crate::portfolio::RebalanceTrigger::Signal {
                                strategy: "Margin Liquidation".to_string(),
                            }],
                            weights_before: BTreeMap::new(),
                            weights_after: BTreeMap::new(),
                            trades: trades.clone(),
                            realized_gains: None,
                        },
                    );
                    if let Some(tracker) = tax_tracker.as_mut() {
                        tracker.record_trades(step_date, &trades);
                    }
                    daily_trades.push((date.clone(), step_date, trades));
                }
                dollar_values.push(0.0);
                net_invested_series.push(running_net_invested);
                twr_values.push(0.0);
                if collect_telemetry {
                    push_telemetry_point(
                        &mut raw_telemetry,
                        StrategyTelemetryPoint {
                            date: date.clone(),
                            gross_exposure_pct: 0.0,
                            trend_exposure: 0.0,
                            ticker_trend_exposure: BTreeMap::new(),
                            weights: BTreeMap::new(),
                        },
                    );
                }
                continue;
            }

            let day_div_yields: BTreeMap<String, f64> = ticker_div_yields
                .iter()
                .filter_map(|(&ticker, yields)| {
                    let &y = yields.get(date.as_str())?;
                    (y > 0.0 && y < 1.0).then(|| (ticker.to_string(), y))
                })
                .collect();

            if !day_div_yields.is_empty() {
                let before_shares = portfolio.leaf_shares();
                let (next_portfolio, gross_dividends) =
                    portfolio.apply_dividends_with_total(&day_prices, &day_div_yields, date)?;
                portfolio = next_portfolio;
                let div_trades = Account::diff_trades_from_shares(
                    &before_shares,
                    &portfolio,
                    &day_prices,
                    date,
                )?;
                if let Some(tracker) = tax_tracker.as_mut() {
                    tracker.record_dividends(step_date, gross_dividends);
                    tracker.record_trades(step_date, &div_trades);
                }
                if !div_trades.is_empty() {
                    daily_trades.push((date.clone(), step_date, div_trades));
                }
            }

            // Annual Tax Drag settlement: on the first trading day on or after April 15, deduct
            // prior calendar year capital gains + dividend taxes directly from portfolio equity.
            if let Some(tracker) = tax_tracker.as_mut()
                && let Some(bill) = tracker.settle_due_tax(step_date)
            {
                let before_val = portfolio.total_value(&day_prices, date)?;
                if before_val > DOLLAR_EPSILON {
                    let before_shares = portfolio.leaf_shares();
                    let weights_before = portfolio.leaf_weights_pct(&day_prices, date)?;
                    portfolio = portfolio.pay_tax(bill.total_tax, &day_prices, date)?;
                    let after_val = portfolio.total_value(&day_prices, date)?;
                    let actual_paid = (before_val - after_val).max(0.0);
                    if actual_paid > REPORTABLE_DOLLAR_EPSILON {
                        tracker.record_paid(&bill, actual_paid);
                        let tax_trades = Account::diff_trades_from_shares(
                            &before_shares,
                            &portfolio,
                            &day_prices,
                            date,
                        )?;
                        tracker.record_trades(step_date, &tax_trades);
                        let weights_after = portfolio.leaf_weights_pct(&day_prices, date)?;
                        push_rebalance_event(
                            &mut rebalance_count,
                            &mut rebalanced_dates,
                            &mut rebalance_events,
                            RebalanceEvent {
                                date: date.clone(),
                                portfolio_value: after_val,
                                triggers: vec![crate::portfolio::RebalanceTrigger::Signal {
                                    strategy: tracker.strategy_name().to_string(),
                                }],
                                weights_before,
                                weights_after,
                                trades: tax_trades.clone(),
                                realized_gains: None,
                            },
                        );
                        if !tax_trades.is_empty() {
                            daily_trades.push((date.clone(), step_date, tax_trades));
                        }
                    }
                }
            }
        }

        let ctx = MarketContext {
            day_index: full_idx,
            sim_start_index: sim_start_idx,
            dates: price_table.dates(),
            prices: &price_table,
        };
        let (account, plan) = apply_strategies_recursive(portfolio, &ctx);

        let cash_flow = plan.cash_flow();
        if cash_flow > 0.0 {
            total_contributed += cash_flow;
            running_net_invested += cash_flow;
            cash_flow_by_date.insert(date.clone(), cash_flow);
            dated_cashflows.push((date.as_str(), cash_flow));
        } else if cash_flow < 0.0 {
            total_withdrawn += -cash_flow;
            running_net_invested += cash_flow;
            cash_flow_by_date.insert(date.clone(), cash_flow);
            dated_cashflows.push((date.as_str(), cash_flow));
        }

        let current_val = account.total_value(&day_prices, date)?;
        dollar_values.push(current_val);
        net_invested_series.push(running_net_invested);

        let twr_val = if day_idx == 0 {
            req.initial_capital
        } else {
            let prev_dollar = dollar_values[day_idx - 1];
            let prev_twr = twr_values[day_idx - 1];
            if prev_dollar > DOLLAR_EPSILON {
                let pre_flow_val = (current_val - cash_flow).max(0.0);
                let daily_ret = (pre_flow_val / prev_dollar) - 1.0;
                (prev_twr * (1.0 + daily_ret)).max(0.0)
            } else {
                prev_twr
            }
        };
        twr_values.push(twr_val);

        portfolio = if plan.needs_rebalance() || current_val <= DOLLAR_EPSILON {
            let triggers = if current_val > DOLLAR_EPSILON {
                plan.rebalance_triggers()
            } else {
                Vec::new()
            };
            let next_account = plan.execute(&account, &day_prices, date)?;
            let trades = Account::diff_trades(&account, &next_account, &day_prices, date)?;
            if !triggers.is_empty() && !trades.is_empty() {
                let before = account.leaf_weights_pct(&day_prices, date)?;
                let after = next_account.leaf_weights_pct(&day_prices, date)?;
                push_rebalance_event(
                    &mut rebalance_count,
                    &mut rebalanced_dates,
                    &mut rebalance_events,
                    RebalanceEvent {
                        date: date.clone(),
                        portfolio_value: current_val,
                        triggers,
                        weights_before: before,
                        weights_after: after,
                        trades: trades.clone(),
                        realized_gains: None,
                    },
                );
            }
            if !trades.is_empty() {
                if let Some(tracker) = tax_tracker.as_mut() {
                    tracker.record_trades(step_date, &trades);
                }
                daily_trades.push((date.clone(), step_date, trades));
            }
            next_account
        } else {
            account
        };

        if collect_telemetry {
            let gross_exposure_pct = portfolio.gross_exposure_pct(&day_prices, date)?;
            let (trend_exposure, ticker_trend_exposure) = if collect_ticker_trend {
                portfolio.trend_exposure_summary()
            } else {
                (1.0, BTreeMap::new())
            };
            let weights = portfolio
                .leaf_weights_pct(&day_prices, date)?
                .into_iter()
                .map(|(k, v)| (k, (v * 10.0).round() / 10.0))
                .collect();
            push_telemetry_point(
                &mut raw_telemetry,
                StrategyTelemetryPoint {
                    date: date.clone(),
                    gross_exposure_pct: (gross_exposure_pct * 10.0).round() / 10.0,
                    trend_exposure,
                    ticker_trend_exposure,
                    weights,
                },
            );
        }
    }

    let strategy_telemetry = if collect_telemetry {
        compact_strategy_telemetry(raw_telemetry, MAX_TELEMETRY_POINTS)
    } else {
        Vec::new()
    };

    // Pure post-pass tax realization over the chronological trade log (decoupled from simulation).
    let tax_report = tax::realize_tax_lots(start_naive, &initial_leaf_shares, &p0, &daily_trades);
    let realized_gains =
        tax::compact_realized_gains(tax_report.daily_realized_gains, MAX_REBALANCE_EVENTS);
    let rebalance_events: Vec<RebalanceEvent> = rebalance_events
        .into_iter()
        .map(|ev| {
            let realized = tax_report.by_date.get(&ev.date).copied();
            RebalanceEvent {
                realized_gains: realized,
                ..ev
            }
        })
        .collect();

    let MetricsOutput {
        metrics: mut port_metrics,
        drawdowns: port_dds,
    } = compute_metrics_with_rf(&common_dates, &twr_values, &daily_rf_pcts)?;
    port_metrics.dividend_yield = annualized_dividend_yield(&common_dates, &portfolio_div_yields);

    // Data-driven: emit money-weighted metrics and dual curves whenever external cash flows
    // actually occurred (regardless of which CashFlow strategy produced them).
    let has_external_cash_flows = total_contributed > 0.0 || total_withdrawn > 0.0;

    let (port_dca_dds, dca_money_weighted_metrics) = if has_external_cash_flows {
        let (dca_dds, dca_max_dd, dca_dd_peak, dca_dd_trough) =
            compute_drawdown_series(&common_dates, &dollar_values);
        let ending_value = dollar_values.last().copied().unwrap_or(req.initial_capital);
        let dollar_gain = ending_value - running_net_invested;
        let xirr =
            compute_xirr(&dated_cashflows, &actual_end, ending_value).unwrap_or(port_metrics.cagr);
        let total_invested = req.initial_capital + total_contributed;
        let total_return = if running_net_invested > REPORTABLE_DOLLAR_EPSILON {
            dollar_gain / running_net_invested
        } else if total_invested > REPORTABLE_DOLLAR_EPSILON {
            dollar_gain / total_invested
        } else {
            0.0
        };
        let mw_sharpe = compute_xirr_adjusted_sharpe(&port_metrics, xirr);
        let mw_metrics = PerformanceMetrics {
            cagr: xirr,
            annualized_volatility: port_metrics.annualized_volatility,
            dividend_yield: port_metrics.dividend_yield,
            max_drawdown: dca_max_dd,
            max_drawdown_peak_date: dca_dd_peak,
            max_drawdown_trough_date: dca_dd_trough,
            sharpe_ratio: mw_sharpe,
            total_return,
            final_value: ending_value,
            best_day: port_metrics.best_day,
            worst_day: port_metrics.worst_day,
        };
        (Some(dca_dds), Some(mw_metrics))
    } else {
        (None, None)
    };

    // Simulate standard ETF benchmarks (only when requested; secondary custom backtest calls
    // pass `include_benchmarks: false` so the Worker skips loading & serializing 8,500+ benchmark rows).
    let emit_full_benchmark_history = req.include_benchmarks
        && !req.align_to_benchmarks
        && req
            .start_date
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        && req.end_date.as_deref().is_none_or(|s| s.trim().is_empty());

    let mut benchmarks = Vec::with_capacity(if req.include_benchmarks {
        catalog.benchmarks().len()
    } else {
        0
    });
    let mut bench_value_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_dd_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_div_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut bench_dca_lookup: HashMap<&str, HashMap<&str, f64>> = HashMap::new();
    let mut benchmark_ending_values: BTreeMap<String, f64> = BTreeMap::new();
    let mut all_series_dates: std::collections::BTreeSet<&str> =
        common_dates.iter().map(String::as_str).collect();

    if req.include_benchmarks {
        for bench in catalog.benchmarks() {
            let ticker = bench.ticker;
            if let Some(bars) = bars_by_ticker.get(ticker) {
                let bench_bars: Vec<&DailyBar> = if emit_full_benchmark_history {
                    bars.iter().collect()
                } else {
                    bars.iter()
                        .filter(|b| {
                            b.date.as_str() >= actual_start.as_str()
                                && b.date.as_str() <= actual_end.as_str()
                        })
                        .collect()
                };

                if bench_bars.len() >= 2 {
                    let b_dates: Vec<String> = bench_bars.iter().map(|b| b.date.clone()).collect();
                    if emit_full_benchmark_history {
                        for b in &bench_bars {
                            all_series_dates.insert(b.date.as_str());
                        }
                    }
                    let base_price = bench_bars[0].adj_close;
                    let b_values: Vec<f64> = bench_bars
                        .iter()
                        .map(|b| req.initial_capital * (b.adj_close / base_price))
                        .collect();

                    let b_rf_pcts = rf_schedule.daily_rates_for_dates(&b_dates);
                    let MetricsOutput {
                        metrics: mut b_metrics,
                        drawdowns: b_dds,
                    } = compute_metrics_with_rf(&b_dates, &b_values, &b_rf_pcts)?;
                    let b_div_map = extract_daily_dividend_yields(bench_bars.iter().copied());
                    let b_daily_divs: Vec<f64> = b_dates
                        .iter()
                        .map(|d| b_div_map.get(d.as_str()).copied().unwrap_or(0.0))
                        .collect();
                    b_metrics.dividend_yield = annualized_dividend_yield(&b_dates, &b_daily_divs);

                    let mut v_map = HashMap::with_capacity(bench_bars.len());
                    let mut dd_map = HashMap::with_capacity(bench_bars.len());
                    for ((b, &v), &dd) in bench_bars.iter().zip(b_values.iter()).zip(b_dds.iter()) {
                        v_map.insert(b.date.as_str(), v);
                        dd_map.insert(b.date.as_str(), dd);
                    }
                    bench_value_lookup.insert(ticker, v_map);
                    bench_dd_lookup.insert(ticker, dd_map);
                    bench_div_lookup.insert(ticker, b_div_map);

                    if has_external_cash_flows {
                        let dca_window_bars: Vec<&DailyBar> = bench_bars
                            .iter()
                            .copied()
                            .filter(|b| {
                                b.date.as_str() >= actual_start.as_str()
                                    && b.date.as_str() <= actual_end.as_str()
                            })
                            .collect();
                        if let Some(first_dca_bar) = dca_window_bars.first() {
                            let mut dca_map = HashMap::with_capacity(dca_window_bars.len());
                            let mut b_shares = req.initial_capital / first_dca_bar.adj_close;
                            let mut last_dca_val = req.initial_capital;
                            for bar in &dca_window_bars {
                                let cur_val = b_shares * bar.adj_close;
                                let cf = cash_flow_by_date.get(&bar.date).copied().unwrap_or(0.0);
                                let after_cf = (cur_val + cf).max(0.0);
                                b_shares = after_cf / bar.adj_close;
                                last_dca_val = after_cf;
                                dca_map.insert(bar.date.as_str(), after_cf);
                            }
                            bench_dca_lookup.insert(ticker, dca_map);
                            benchmark_ending_values.insert(ticker.to_string(), last_dca_val);
                        }
                    }

                    if let (Some(b_start), Some(b_end)) = (b_dates.first(), b_dates.last()) {
                        let same_window = b_start == &actual_start && b_end == &actual_end;
                        benchmarks.push(BenchmarkResult {
                            ticker: ticker.to_string(),
                            label: bench.label.to_string(),
                            description: bench.description.to_string(),
                            start_date: b_start.clone(),
                            end_date: b_end.clone(),
                            same_window,
                            expense_ratio_pct: catalog.resolve_expense_ratio(ticker, None),
                            metrics: b_metrics,
                            allocations: vec![AllocationInput {
                                ticker: ticker.to_string(),
                                weight: 100.0,
                            }],
                        });
                    }
                }
            }
        }
    }

    let series: Vec<BacktestPoint> = common_dates
        .iter()
        .enumerate()
        .map(|(i, date)| BacktestPoint {
            date: date.clone(),
            value: twr_values[i],
            dd: port_dds[i],
            rebalanced: rebalanced_dates.contains(date),
            rf_pct: Some(daily_rf_pcts[i]),
            div_yield: {
                let y = portfolio_div_yields[i];
                (y >= MIN_DAILY_DIVIDEND_YIELD).then_some(y)
            },
            dca_value: has_external_cash_flows.then_some(dollar_values[i]),
            dca_dd: port_dca_dds.as_ref().map(|dds| dds[i]),
            net_invested: has_external_cash_flows.then_some(net_invested_series[i]),
        })
        .collect();

    let benchmark_series: Vec<BenchmarkPoint> = if req.include_benchmarks {
        let series_dates: Vec<String> = all_series_dates.into_iter().map(str::to_string).collect();
        let series_rf_pcts = rf_schedule.daily_rates_for_dates(&series_dates);
        series_dates
            .iter()
            .enumerate()
            .map(|(idx, date)| {
                let date_str = date.as_str();
                let mut bench_vals = BTreeMap::new();
                let mut bench_dds = BTreeMap::new();
                let mut bench_divs = BTreeMap::new();
                let mut bench_dca_vals = BTreeMap::new();
                for b in &benchmarks {
                    let b_ticker = b.ticker.as_str();
                    if let Some(&v) = bench_value_lookup
                        .get(b_ticker)
                        .and_then(|m| m.get(date_str))
                    {
                        bench_vals.insert(b.ticker.clone(), v);
                    }
                    if let Some(&d) = bench_dd_lookup.get(b_ticker).and_then(|m| m.get(date_str)) {
                        bench_dds.insert(b.ticker.clone(), d);
                    }
                    if let Some(&dy) = bench_div_lookup.get(b_ticker).and_then(|m| m.get(date_str))
                    {
                        bench_divs.insert(b.ticker.clone(), dy);
                    }
                    if has_external_cash_flows
                        && let Some(&dv) =
                            bench_dca_lookup.get(b_ticker).and_then(|m| m.get(date_str))
                    {
                        bench_dca_vals.insert(b.ticker.clone(), dv);
                    }
                }
                BenchmarkPoint {
                    date: date.clone(),
                    benchmarks: bench_vals,
                    benchmark_dds: bench_dds,
                    benchmarks_dca: bench_dca_vals,
                    rf_pct: Some(series_rf_pcts[idx]),
                    benchmark_divs: bench_divs,
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let effective_allocs = spec.effective_leaf_allocations();
    let mut ticker_coverage = Vec::new();
    let mut seen_cov = HashSet::new();
    for ticker in &leaf_tickers {
        if seen_cov.insert(ticker.as_str())
            && let Some(cov) = coverage_by_ticker.get(ticker)
        {
            ticker_coverage.push(cov.clone());
        }
    }

    let portfolio_expense_ratio =
        catalog.aggregate_weighted_expense_ratio(effective_allocs.iter().map(|a| {
            (
                a.ticker.as_str(),
                a.weight,
                coverage_by_ticker
                    .get(&a.ticker)
                    .and_then(|c| c.name.as_deref()),
            )
        }));

    let mut strategy_metadata = Vec::new();
    collect_strategy_metadata(&spec, &mut strategy_metadata);
    let strategy_names = strategy_metadata.iter().map(|m| m.name.clone()).collect();

    let dca_summary = if has_external_cash_flows {
        let ending_value = dollar_values.last().copied().unwrap_or(req.initial_capital);
        Some(DcaSummary {
            total_contributed,
            total_withdrawn,
            net_invested: running_net_invested,
            ending_value,
            dollar_gain: ending_value - running_net_invested,
            benchmark_ending_values,
            money_weighted_metrics: dca_money_weighted_metrics,
        })
    } else {
        None
    };

    Ok(BacktestResponse {
        start_date: actual_start,
        end_date: actual_end,
        trading_days: common_dates.len(),
        years,
        initial_capital: req.initial_capital,
        risk_free_rate: rf_schedule.as_rate(),
        risk_free_rate_pct: effective_rf_pct,
        limiting_ticker,
        ticker_coverage,
        portfolio: PortfolioResult {
            label: spec.name,
            allocations: effective_allocs,
            rebalance_count,
            rebalance_events,
            realized_gains,
            tax_drag_summary: tax_tracker.map(|t| t.summary()),
            expense_ratio_pct: portfolio_expense_ratio,
            metrics: port_metrics,
            strategies: strategy_names,
            strategy_metadata,
            strategy_telemetry,
        },
        benchmarks,
        series,
        benchmark_series,
        dca_summary,
    })
}

/// Compacts daily strategy telemetry to at most `max_points` entries while preserving first/last
/// dates and prioritizing trend exposure transitions (plus the immediately preceding day).
fn compact_strategy_telemetry(
    mut points: Vec<StrategyTelemetryPoint>,
    max_points: usize,
) -> Vec<StrategyTelemetryPoint> {
    if max_points == 0 {
        return Vec::new();
    }
    let n = points.len();
    if n <= max_points {
        return points;
    }
    if max_points == 1 {
        points.truncate(1);
        return points;
    }

    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;

    for i in 1..n {
        let prev = &points[i - 1];
        let cur = &points[i];
        let trend_changed = (cur.trend_exposure - prev.trend_exposure).abs()
            > TELEMETRY_CHANGE_EPSILON
            || cur.ticker_trend_exposure != prev.ticker_trend_exposure;
        if trend_changed {
            keep[i - 1] = true;
            keep[i] = true;
        }
    }

    let stride = (n as f64 / max_points as f64).ceil().max(1.0) as usize;
    for i in (0..n).step_by(stride) {
        keep[i] = true;
    }

    let kept_indices: Vec<usize> = keep
        .iter()
        .enumerate()
        .filter_map(|(i, &k)| k.then_some(i))
        .collect();

    // Enforce the hard upper bound `output.len() <= max_points` even when daily trend flips
    // exceed the budget, always keeping the first and last dates.
    let final_keep = if kept_indices.len() <= max_points {
        keep
    } else {
        let mut bounded = vec![false; n];
        let last_kept = kept_indices.len() - 1;
        bounded[kept_indices[0]] = true;
        bounded[kept_indices[last_kept]] = true;
        for slot in 1..(max_points - 1) {
            let pick = (slot * last_kept) / (max_points - 1);
            bounded[kept_indices[pick]] = true;
        }
        bounded
    };

    points
        .into_iter()
        .enumerate()
        .filter_map(|(i, pt)| final_keep[i].then_some(pt))
        .collect()
}
