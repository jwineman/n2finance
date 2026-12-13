//! Pre-inception index/ticker stitching, synthetic portfolio backfill simulation (supporting both
//! common-start and staggered-inception baskets), and logical-to-source [`MarketData`] assembly
//! parameterized by an injected [`AssetCatalog`].

use super::source::{BackfillSource, InceptionMode, PriceSource, SpliceBoundary};
use super::{DataStore, MarketData};
use crate::backtest::{
    RISK_FREE_RATE_TICKER, RiskFreeSchedule, run_portfolio_backtest_with_catalog,
};
use crate::catalog::{AssetCatalog, MAX_PRICE_FEED_CHAIN_DEPTH};
use crate::error::MarketDataError;
use crate::models::{BacktestRequest, DailyBar, DataOrigin, PriceSeries, RiskFreeRate};
use crate::onchain::{canonical_defillama_coingecko_symbol, parse_canonical_onchain};
use crate::portfolio::{AllocationTarget, Portfolio, PortfolioSlice};
use chrono::NaiveDate;
use futures_util::future::join_all;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Hard per-request cap on total synthetic portfolio regime backtest executions across all
/// `BackfillSource::Portfolio` rules so adversarial DAGs / staggered baskets cannot exhaust CPU.
pub(crate) const MAX_SYNTHETIC_PORTFOLIO_RUNS_PER_REQUEST: usize = 48;

struct SynthesisContext {
    resolved_tickers: HashMap<String, Option<Vec<DailyBar>>>,
    remaining_runs: usize,
}

impl SynthesisContext {
    fn new() -> Self {
        Self {
            resolved_tickers: HashMap::new(),
            remaining_runs: MAX_SYNTHETIC_PORTFOLIO_RUNS_PER_REQUEST,
        }
    }
}

fn collect_source_symbols_recursive(
    ticker: &str,
    catalog: &AssetCatalog,
    depth: usize,
    visiting: &mut HashSet<String>,
    best_depth: &mut HashMap<String, usize>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH {
        return;
    }
    if best_depth.get(ticker).is_some_and(|&prev| prev <= depth) {
        return;
    }
    if !visiting.insert(ticker.to_string()) {
        return;
    }
    best_depth.insert(ticker.to_string(), depth);

    let source = catalog.resolve_price_source(ticker);
    let primary = source.primary_symbol().to_string();
    if seen.insert(primary.clone()) {
        out.push(primary.clone());
    }

    if let PriceSource::Proxy { source_symbol, .. } = &source {
        collect_source_symbols_recursive(
            source_symbol,
            catalog,
            depth + 1,
            visiting,
            best_depth,
            seen,
            out,
        );
    } else if let PriceSource::Live {
        backfill: Some(backfill),
        ..
    } = &source
    {
        match &backfill.source {
            BackfillSource::Ticker { symbol } => {
                collect_source_symbols_recursive(
                    symbol,
                    catalog,
                    depth + 1,
                    visiting,
                    best_depth,
                    seen,
                    out,
                );
            }
            BackfillSource::StoredIndex { .. } => {}
            BackfillSource::Portfolio { portfolio, .. } => {
                for leaf in portfolio.leaf_tickers() {
                    collect_source_symbols_recursive(
                        &leaf,
                        catalog,
                        depth + 1,
                        visiting,
                        best_depth,
                        seen,
                        out,
                    );
                }
                if seen.insert(RISK_FREE_RATE_TICKER.to_string()) {
                    out.push(RISK_FREE_RATE_TICKER.to_string());
                }
            }
        }
    }

    visiting.remove(ticker);
}

pub(super) fn deduplicated_source_symbols(
    logical_tickers: &[String],
    catalog: &AssetCatalog,
) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut visiting: HashSet<String> = HashSet::new();
    let mut best_depth: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        collect_source_symbols_recursive(
            ticker,
            catalog,
            0,
            &mut visiting,
            &mut best_depth,
            &mut seen,
            &mut out,
        );
    }
    out
}

fn collect_backfill_index_symbols_recursive(
    ticker: &str,
    catalog: &AssetCatalog,
    depth: usize,
    visiting: &mut HashSet<String>,
    best_depth: &mut HashMap<String, usize>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH {
        return;
    }
    if best_depth.get(ticker).is_some_and(|&prev| prev <= depth) {
        return;
    }
    if !visiting.insert(ticker.to_string()) {
        return;
    }
    best_depth.insert(ticker.to_string(), depth);

    let source = catalog.resolve_price_source(ticker);
    if let PriceSource::Proxy { source_symbol, .. } = &source {
        collect_backfill_index_symbols_recursive(
            source_symbol,
            catalog,
            depth + 1,
            visiting,
            best_depth,
            seen,
            out,
        );
    } else if let PriceSource::Live {
        backfill: Some(backfill),
        ..
    } = &source
    {
        match &backfill.source {
            BackfillSource::StoredIndex { symbol } => {
                if seen.insert(symbol.clone()) {
                    out.push(symbol.clone());
                }
            }
            BackfillSource::Ticker { symbol } => {
                collect_backfill_index_symbols_recursive(
                    symbol,
                    catalog,
                    depth + 1,
                    visiting,
                    best_depth,
                    seen,
                    out,
                );
            }
            BackfillSource::Portfolio { portfolio, .. } => {
                for leaf in portfolio.leaf_tickers() {
                    collect_backfill_index_symbols_recursive(
                        &leaf,
                        catalog,
                        depth + 1,
                        visiting,
                        best_depth,
                        seen,
                        out,
                    );
                }
            }
        }
    }

    visiting.remove(ticker);
}

pub(super) fn deduplicated_backfill_symbols(
    logical_tickers: &[String],
    catalog: &AssetCatalog,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut visiting = HashSet::new();
    let mut best_depth: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for ticker in logical_tickers {
        collect_backfill_index_symbols_recursive(
            ticker,
            catalog,
            0,
            &mut visiting,
            &mut best_depth,
            &mut seen,
            &mut out,
        );
    }
    out
}

/// Collects `dl:coingecko:<id>` symbols for loaded on-chain assets whose catalog rule permits
/// automatic DefiLlama pre-inception stitching.
pub(super) fn auto_defillama_symbols(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    catalog: &AssetCatalog,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ticker in logical_tickers {
        let PriceSource::Live {
            symbol,
            backfill: None,
            disable_auto_backfill: false,
        } = catalog.resolve_price_source(ticker)
        else {
            continue;
        };
        if parse_canonical_onchain(&symbol).is_none() {
            continue;
        }
        let Some((series, _)) = series_by_source.get(&symbol) else {
            continue;
        };
        let Some(cg_id) = series.metadata.coingecko_id.as_deref() else {
            continue;
        };
        let Some(dl_sym) = canonical_defillama_coingecko_symbol(cg_id) else {
            continue;
        };
        if !series_by_source.contains_key(&dl_sym) && seen.insert(dl_sym.clone()) {
            out.push(dl_sym);
        }
    }
    out
}

fn is_valid_price_bar(bar: &DailyBar) -> bool {
    bar.close.is_finite() && bar.adj_close.is_finite() && bar.close > 0.0 && bar.adj_close > 0.0
}

/// Stitches pre-inception historical bars onto the front of `live_bars` at `boundary`.
///
/// `fee_drag_bps` is signed: positive values deduct an annual expense ratio drag from pre-inception
/// returns (e.g. `+25` bps for ETF fees vs a fee-free academic index), while negative values add
/// back annual fee savings (e.g. `-75` bps when backfilling a cheaper ETF with pricier mutual funds).
#[must_use]
pub fn stitch_pre_inception_bars(
    live_bars: &[DailyBar],
    backfill_bars: &[DailyBar],
    fee_drag_bps: f64,
    boundary: &SpliceBoundary,
) -> Option<(Vec<DailyBar>, String)> {
    let live_tail: &[DailyBar] = match boundary {
        SpliceBoundary::LiveInception => live_bars,
        SpliceBoundary::BeforeDate { date: cutoff } => {
            let start_idx = live_bars.partition_point(|b| b.date.as_str() < cutoff.as_str());
            &live_bars[start_idx..]
        }
    };
    let first_live = live_tail.first().filter(|b| is_valid_price_bar(b))?;
    let splice_date = first_live.date.as_str();

    let valid_pre: Vec<&DailyBar> = backfill_bars
        .iter()
        .filter(|b| b.date.as_str() < splice_date && is_valid_price_bar(b))
        .collect();
    let &last_pre = valid_pre.last()?;

    let anchor = backfill_bars
        .iter()
        .find(|b| b.date.as_str() == splice_date && is_valid_price_bar(b))
        .unwrap_or(last_pre);

    let anchor_date = NaiveDate::parse_from_str(&anchor.date, "%Y-%m-%d").ok();
    let base_close_scale = first_live.close / anchor.close;
    let base_adj_scale = first_live.adj_close / anchor.adj_close;
    let annual_fee = (fee_drag_bps / 10_000.0).clamp(-0.25, 0.25);

    let stitched: Vec<DailyBar> = valid_pre
        .into_iter()
        .map(|bar| {
            let fee_multiplier = if annual_fee.abs() > 0.0
                && let (Some(a_dt), Ok(b_dt)) = (
                    anchor_date,
                    NaiveDate::parse_from_str(&bar.date, "%Y-%m-%d"),
                ) {
                let dt_years = ((a_dt - b_dt).num_days().max(0) as f64) / 365.25;
                (1.0 - annual_fee).powf(-dt_years)
            } else {
                1.0
            };
            DailyBar {
                date: bar.date.clone(),
                close: bar.close * base_close_scale * fee_multiplier,
                adj_close: bar.adj_close * base_adj_scale * fee_multiplier,
            }
        })
        .chain(live_tail.iter().cloned())
        .collect();

    Some((stitched, first_live.date.clone()))
}

pub(super) async fn load_backfills_from_store<S: DataStore>(
    store: &S,
    logical_tickers: &[String],
    catalog: &AssetCatalog,
) -> Result<HashMap<String, Vec<DailyBar>>, MarketDataError> {
    let backfill_symbols = deduplicated_backfill_symbols(logical_tickers, catalog);
    if backfill_symbols.is_empty() {
        return Ok(HashMap::new());
    }
    let tasks = backfill_symbols.into_iter().map(|sym| async move {
        let res = store.ticker(&sym).await;
        (sym, res)
    });
    let results = join_all(tasks).await;

    let mut by_source = HashMap::with_capacity(results.len());
    for (sym, res) in results {
        if let Some(entry) = res?
            && !entry.bars.is_empty()
        {
            by_source.insert(format!("index:{sym}"), entry.bars);
        }
    }
    Ok(by_source)
}

fn resolve_ticker_bars_recursive(
    ticker: &str,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &HashMap<String, Vec<DailyBar>>,
    catalog: &AssetCatalog,
    depth: usize,
    ctx: &mut SynthesisContext,
) -> Option<Vec<DailyBar>> {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH {
        return None;
    }
    if let Some(cached) = ctx.resolved_tickers.get(ticker) {
        return cached.clone();
    }

    let source = catalog.resolve_price_source(ticker);
    let primary_sym = source.primary_symbol();
    let Some((series, _)) = series_by_source.get(primary_sym) else {
        ctx.resolved_tickers.insert(ticker.to_string(), None);
        return None;
    };

    let resolved = match source {
        PriceSource::Proxy { source_symbol, .. } => {
            if let Some(chained) = resolve_ticker_bars_recursive(
                &source_symbol,
                series_by_source,
                backfills_by_source,
                catalog,
                depth + 1,
                ctx,
            ) {
                Some(chained)
            } else {
                Some(series.bars.clone())
            }
        }
        PriceSource::Live {
            backfill: Some(backfill),
            ..
        } => {
            let bf_bars = match &backfill.source {
                BackfillSource::StoredIndex { .. } => backfills_by_source
                    .get(&backfill.lookup_key(ticker))
                    .cloned(),
                BackfillSource::Ticker { symbol } => resolve_ticker_bars_recursive(
                    symbol,
                    series_by_source,
                    backfills_by_source,
                    catalog,
                    depth + 1,
                    ctx,
                ),
                BackfillSource::Portfolio {
                    portfolio,
                    inception_mode,
                } => backfills_by_source
                    .get(&backfill.lookup_key(ticker))
                    .cloned()
                    .or_else(|| {
                        let splice_cutoff = match &backfill.boundary {
                            SpliceBoundary::BeforeDate { date } => Some(date.as_str()),
                            SpliceBoundary::LiveInception => {
                                series.bars.first().map(|b| b.date.as_str())
                            }
                        };
                        synthesize_portfolio_bars_inner(
                            portfolio.as_ref().clone(),
                            *inception_mode,
                            series_by_source,
                            backfills_by_source,
                            splice_cutoff,
                            catalog,
                            depth + 1,
                            ctx,
                        )
                    }),
            };
            if let Some(bf) = bf_bars
                && let Some((stitched, _)) = stitch_pre_inception_bars(
                    &series.bars,
                    &bf,
                    backfill.fee_drag_bps,
                    &backfill.boundary,
                )
            {
                Some(stitched)
            } else {
                Some(series.bars.clone())
            }
        }
        PriceSource::Live { backfill: None, .. } => Some(series.bars.clone()),
    };

    ctx.resolved_tickers
        .insert(ticker.to_string(), resolved.clone());
    resolved
}

fn slice_leaf_tickers(slice: &PortfolioSlice) -> Vec<String> {
    match &slice.target {
        AllocationTarget::Ticker { symbol } => vec![symbol.clone()],
        AllocationTarget::Portfolio { portfolio } => portfolio.leaf_tickers(),
    }
}

fn run_single_portfolio_regime(
    spec: Portfolio,
    sub_bars: HashMap<String, Vec<DailyBar>>,
    irx_bars: Option<&[DailyBar]>,
    start_date: Option<&str>,
    end_date: Option<&str>,
    catalog: &AssetCatalog,
    ctx: &mut SynthesisContext,
) -> Option<Vec<DailyBar>> {
    if ctx.remaining_runs == 0 {
        return None;
    }
    ctx.remaining_runs -= 1;

    let rf_schedule = RiskFreeSchedule::from_rate(RiskFreeRate::Historical, irx_bars);
    let sub_market_data = MarketData::from_bars(sub_bars);

    let req = BacktestRequest {
        portfolio: spec.clone(),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: start_date.map(str::to_string),
        end_date: end_date.map(str::to_string),
        price_feeds: BTreeMap::new(),
    };

    let resp =
        run_portfolio_backtest_with_catalog(&req, spec, rf_schedule, &sub_market_data, catalog)
            .ok()?;
    if resp.series.len() < 2 {
        return None;
    }

    Some(
        resp.series
            .into_iter()
            .map(|pt| DailyBar {
                date: pt.date,
                close: pt.value,
                adj_close: pt.value,
            })
            .collect(),
    )
}

#[allow(clippy::too_many_arguments)]
fn synthesize_portfolio_bars_inner(
    spec: Portfolio,
    inception_mode: InceptionMode,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<String, Vec<DailyBar>>,
    max_end_date: Option<&str>,
    catalog: &AssetCatalog,
    depth: usize,
    ctx: &mut SynthesisContext,
) -> Option<Vec<DailyBar>> {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH || ctx.remaining_runs == 0 {
        return None;
    }

    let irx_bars = series_by_source
        .get(RISK_FREE_RATE_TICKER)
        .map(|(series, _)| series.bars.as_slice());

    match inception_mode {
        InceptionMode::CommonStart => {
            let leaf_tickers = spec.leaf_tickers();
            let mut sub_bars = HashMap::with_capacity(leaf_tickers.len());
            for ticker in &leaf_tickers {
                let full_bars = resolve_ticker_bars_recursive(
                    ticker,
                    series_by_source,
                    stored_backfills,
                    catalog,
                    depth + 1,
                    ctx,
                )?;
                let slice = match max_end_date {
                    Some(cutoff) => {
                        let end = full_bars.partition_point(|b| b.date.as_str() <= cutoff);
                        &full_bars[..end]
                    }
                    None => full_bars.as_slice(),
                };
                if slice.len() < 2 {
                    return None;
                }
                sub_bars.insert(ticker.clone(), slice.to_vec());
            }
            run_single_portfolio_regime(spec, sub_bars, irx_bars, None, max_end_date, catalog, ctx)
        }
        InceptionMode::AvailableSlices => {
            // Resolve available bars for each leaf ticker up through `max_end_date`.
            let mut all_leaf_bars: HashMap<String, Vec<DailyBar>> = HashMap::new();
            for ticker in spec.leaf_tickers() {
                if all_leaf_bars.contains_key(&ticker) {
                    continue;
                }
                if let Some(full_bars) = resolve_ticker_bars_recursive(
                    &ticker,
                    series_by_source,
                    stored_backfills,
                    catalog,
                    depth + 1,
                    ctx,
                ) {
                    let slice = match max_end_date {
                        Some(cutoff) => {
                            let end = full_bars.partition_point(|b| b.date.as_str() <= cutoff);
                            &full_bars[..end]
                        }
                        None => full_bars.as_slice(),
                    };
                    if slice.len() >= 2 {
                        all_leaf_bars.insert(ticker, slice.to_vec());
                    }
                }
            }

            // Determine each top-level slice's entry date (latest start among its own leaves).
            let mut available_slices: Vec<(PortfolioSlice, String)> = Vec::new();
            for slice in &spec.slices {
                let leaves = slice_leaf_tickers(slice);
                if leaves.is_empty() {
                    continue;
                }
                let mut entry_date: Option<String> = None;
                let mut all_present = true;
                for leaf in &leaves {
                    let Some(first) = all_leaf_bars
                        .get(leaf)
                        .and_then(|bars| bars.first())
                        .map(|b| b.date.as_str())
                    else {
                        all_present = false;
                        break;
                    };
                    entry_date = Some(match entry_date {
                        Some(cur) if first <= cur.as_str() => cur,
                        _ => first.to_string(),
                    });
                }
                if all_present && let Some(start) = entry_date {
                    available_slices.push((slice.clone(), start));
                }
            }
            if available_slices.is_empty() {
                return None;
            }

            let mut milestones: Vec<String> = available_slices
                .iter()
                .map(|(_, start)| start.clone())
                .collect();
            milestones.sort();
            milestones.dedup();

            let mut accumulated: Option<Vec<DailyBar>> = None;
            for (idx, regime_start) in milestones.iter().enumerate() {
                if ctx.remaining_runs == 0 {
                    break;
                }
                let active: Vec<&PortfolioSlice> = available_slices
                    .iter()
                    .filter(|(_, start)| start.as_str() <= regime_start.as_str())
                    .map(|(slice, _)| slice)
                    .collect();
                let weight_sum: f64 = active.iter().map(|s| s.weight).sum();
                if active.is_empty() || !weight_sum.is_finite() || weight_sum <= 0.0 {
                    continue;
                }

                let normalized_slices: Vec<PortfolioSlice> = active
                    .iter()
                    .map(|s| PortfolioSlice {
                        target: s.target.clone(),
                        weight: (s.weight / weight_sum) * 100.0,
                    })
                    .collect();

                let regime_portfolio = Portfolio {
                    name: spec.name.clone(),
                    slices: normalized_slices,
                    strategies: spec.strategies.clone(),
                };
                let mut regime_bars: HashMap<String, Vec<DailyBar>> = HashMap::new();
                for leaf in regime_portfolio.leaf_tickers() {
                    if let Some(bars) = all_leaf_bars.get(&leaf) {
                        regime_bars.insert(leaf, bars.clone());
                    }
                }
                let regime_end = milestones.get(idx + 1).map(String::as_str).or(max_end_date);

                let Some(segment) = run_single_portfolio_regime(
                    regime_portfolio,
                    regime_bars,
                    irx_bars,
                    Some(regime_start.as_str()),
                    regime_end,
                    catalog,
                    ctx,
                ) else {
                    continue;
                };

                accumulated = match accumulated {
                    None => Some(segment),
                    Some(prev) => {
                        match stitch_pre_inception_bars(
                            &segment,
                            &prev,
                            0.0,
                            &SpliceBoundary::LiveInception,
                        ) {
                            Some((stitched, _)) => Some(stitched),
                            None => Some(prev),
                        }
                    }
                };
            }

            accumulated
        }
    }
}

/// Simulates a [`Portfolio`] up through `max_end_date` to produce pre-inception daily bars using
/// [`AssetCatalog::default`] and [`InceptionMode::CommonStart`].
#[must_use]
pub fn synthesize_portfolio_bars(
    spec: Portfolio,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<String, Vec<DailyBar>>,
    max_end_date: Option<&str>,
) -> Option<Vec<DailyBar>> {
    synthesize_portfolio_bars_with_catalog(
        spec,
        series_by_source,
        stored_backfills,
        max_end_date,
        &AssetCatalog::default(),
    )
}

/// Simulates a [`Portfolio`] up through `max_end_date` using an explicit [`AssetCatalog`] and
/// [`InceptionMode::CommonStart`].
#[must_use]
pub fn synthesize_portfolio_bars_with_catalog(
    spec: Portfolio,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<String, Vec<DailyBar>>,
    max_end_date: Option<&str>,
    catalog: &AssetCatalog,
) -> Option<Vec<DailyBar>> {
    let mut ctx = SynthesisContext::new();
    synthesize_portfolio_bars_inner(
        spec,
        InceptionMode::CommonStart,
        series_by_source,
        stored_backfills,
        max_end_date,
        catalog,
        0,
        &mut ctx,
    )
}

fn populate_ticker_backfills(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &mut HashMap<String, Vec<DailyBar>>,
    catalog: &AssetCatalog,
    ctx: &mut SynthesisContext,
) {
    let mut resolved_entries: Vec<(String, Vec<DailyBar>)> = Vec::new();
    let mut scheduled: HashSet<String> = HashSet::new();

    for ticker in logical_tickers {
        let PriceSource::Live {
            backfill: Some(backfill),
            ..
        } = catalog.resolve_price_source(ticker)
        else {
            continue;
        };

        let BackfillSource::Ticker { symbol } = &backfill.source else {
            continue;
        };
        let key = backfill.lookup_key(ticker);
        if backfills_by_source.contains_key(&key) || !scheduled.insert(key.clone()) {
            continue;
        }

        if let Some(bars) = resolve_ticker_bars_recursive(
            symbol,
            series_by_source,
            backfills_by_source,
            catalog,
            0,
            ctx,
        ) {
            resolved_entries.push((key, bars));
        }
    }

    for (key, bars) in resolved_entries {
        backfills_by_source.insert(key, bars);
    }
}

fn populate_synthetic_backfills(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &mut HashMap<String, Vec<DailyBar>>,
    catalog: &AssetCatalog,
    ctx: &mut SynthesisContext,
) {
    let mut synthesized_entries: Vec<(String, Vec<DailyBar>)> = Vec::new();
    let mut scheduled: HashSet<String> = HashSet::new();

    for ticker in logical_tickers {
        let PriceSource::Live {
            symbol,
            backfill: Some(backfill),
            ..
        } = catalog.resolve_price_source(ticker)
        else {
            continue;
        };

        let key = backfill.lookup_key(ticker);
        let BackfillSource::Portfolio {
            portfolio,
            inception_mode,
        } = backfill.source
        else {
            continue;
        };
        if backfills_by_source.contains_key(&key) || !scheduled.insert(key.clone()) {
            continue;
        }

        let splice_cutoff = match &backfill.boundary {
            SpliceBoundary::BeforeDate { date } => Some(date.as_str()),
            SpliceBoundary::LiveInception => series_by_source
                .get(&symbol)
                .and_then(|(s, _)| s.bars.first())
                .map(|b| b.date.as_str()),
        };

        if let Some(synthesized) = synthesize_portfolio_bars_inner(
            *portfolio,
            inception_mode,
            series_by_source,
            backfills_by_source,
            splice_cutoff,
            catalog,
            0,
            ctx,
        ) {
            synthesized_entries.push((key, synthesized));
        }
    }

    for (key, bars) in synthesized_entries {
        backfills_by_source.insert(key, bars);
    }
}

pub(super) fn assemble_market_data(
    logical_tickers: &[String],
    series_by_source: HashMap<String, (PriceSeries, DataOrigin)>,
    mut backfills_by_source: HashMap<String, Vec<DailyBar>>,
    catalog: &AssetCatalog,
) -> MarketData {
    let mut ctx = SynthesisContext::new();
    populate_ticker_backfills(
        logical_tickers,
        &series_by_source,
        &mut backfills_by_source,
        catalog,
        &mut ctx,
    );
    populate_synthetic_backfills(
        logical_tickers,
        &series_by_source,
        &mut backfills_by_source,
        catalog,
        &mut ctx,
    );

    let mut bars_by_ticker = HashMap::with_capacity(logical_tickers.len());
    let mut coverage_by_ticker = HashMap::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        let source = catalog.resolve_price_source(ticker);
        let primary_sym = source.primary_symbol().to_string();

        if let Some((series, origin)) = series_by_source.get(&primary_sym) {
            let auto_dl = match &source {
                PriceSource::Live {
                    symbol,
                    backfill: None,
                    disable_auto_backfill: false,
                } if parse_canonical_onchain(symbol).is_some() => {
                    series.metadata.coingecko_id.as_deref().and_then(|cg_id| {
                        let dl_sym = canonical_defillama_coingecko_symbol(cg_id)?;
                        series_by_source
                            .get(&dl_sym)
                            .map(|(dl_series, _)| (cg_id, dl_series.bars.as_slice()))
                    })
                }
                _ => None,
            };

            let (bars, coverage) = source.materialize(
                ticker,
                series.clone(),
                *origin,
                &backfills_by_source,
                auto_dl,
            );
            coverage_by_ticker.insert(ticker.clone(), coverage);
            bars_by_ticker.insert(ticker.clone(), bars);
        }
    }
    MarketData {
        bars_by_ticker,
        coverage_by_ticker,
    }
}
