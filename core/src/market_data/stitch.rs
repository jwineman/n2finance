//! Pre-inception index/ticker stitching, synthetic portfolio backfill simulation, and
//! logical-to-source [`MarketData`] assembly parameterized by an injected [`AssetCatalog`].

use super::source::{BackfillSource, PriceSource, SpliceBoundary};
use super::{DataStore, MarketData};
use crate::backtest::{
    RISK_FREE_RATE_TICKER, RiskFreeSchedule, run_portfolio_backtest_with_catalog,
};
use crate::catalog::{AssetCatalog, MAX_PRICE_FEED_CHAIN_DEPTH};
use crate::error::MarketDataError;
use crate::models::{BacktestRequest, DailyBar, DataOrigin, PriceSeries, RiskFreeRate};
use crate::onchain::{canonical_defillama_coingecko_symbol, parse_canonical_onchain};
use crate::portfolio::Portfolio;
use chrono::NaiveDate;
use futures_util::future::join_all;
use std::collections::{HashMap, HashSet};

fn collect_source_symbols_recursive(
    ticker: &str,
    catalog: &AssetCatalog,
    depth: usize,
    visiting: &mut HashSet<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH || !visiting.insert(ticker.to_string()) {
        return;
    }

    let source = catalog.resolve_price_source(ticker);
    let primary = source.primary_symbol().to_string();
    if seen.insert(primary.clone()) {
        out.push(primary.clone());
    }

    if let PriceSource::Proxy { source_symbol, .. } = &source {
        collect_source_symbols_recursive(source_symbol, catalog, depth + 1, visiting, seen, out);
    } else if let PriceSource::Live {
        backfill: Some(backfill),
        ..
    } = &source
    {
        match &backfill.source {
            BackfillSource::Ticker { symbol } => {
                collect_source_symbols_recursive(symbol, catalog, depth + 1, visiting, seen, out);
            }
            BackfillSource::StoredIndex { .. } => {}
            BackfillSource::Portfolio { portfolio } => {
                for leaf in portfolio.leaf_tickers() {
                    collect_source_symbols_recursive(
                        &leaf,
                        catalog,
                        depth + 1,
                        visiting,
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
    let mut out = Vec::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        collect_source_symbols_recursive(ticker, catalog, 0, &mut visiting, &mut seen, &mut out);
    }
    out
}

fn collect_backfill_index_symbols_recursive(
    ticker: &str,
    catalog: &AssetCatalog,
    depth: usize,
    visiting: &mut HashSet<String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH || !visiting.insert(ticker.to_string()) {
        return;
    }

    let source = catalog.resolve_price_source(ticker);
    if let PriceSource::Proxy { source_symbol, .. } = &source {
        collect_backfill_index_symbols_recursive(
            source_symbol,
            catalog,
            depth + 1,
            visiting,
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
                    seen,
                    out,
                );
            }
            BackfillSource::Portfolio { portfolio } => {
                for leaf in portfolio.leaf_tickers() {
                    collect_backfill_index_symbols_recursive(
                        &leaf,
                        catalog,
                        depth + 1,
                        visiting,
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
    let mut out = Vec::new();
    for ticker in logical_tickers {
        collect_backfill_index_symbols_recursive(
            ticker,
            catalog,
            0,
            &mut visiting,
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
    let annual_fee = (fee_drag_bps / 10_000.0).clamp(0.0, 0.25);

    let stitched: Vec<DailyBar> = valid_pre
        .into_iter()
        .map(|bar| {
            let fee_multiplier = if annual_fee > 0.0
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
) -> Option<Vec<DailyBar>> {
    if depth > MAX_PRICE_FEED_CHAIN_DEPTH {
        return None;
    }

    let source = catalog.resolve_price_source(ticker);
    let primary_sym = source.primary_symbol();
    let (series, _) = series_by_source.get(primary_sym)?;

    match source {
        PriceSource::Proxy { source_symbol, .. } => {
            if let Some(chained) = resolve_ticker_bars_recursive(
                &source_symbol,
                series_by_source,
                backfills_by_source,
                catalog,
                depth + 1,
            ) {
                return Some(chained);
            }
            Some(series.bars.clone())
        }
        PriceSource::Live {
            backfill: Some(backfill),
            ..
        } => {
            let bf_bars = match &backfill.source {
                BackfillSource::StoredIndex { .. } => {
                    backfills_by_source.get(&backfill.lookup_key()).cloned()
                }
                BackfillSource::Ticker { symbol } => resolve_ticker_bars_recursive(
                    symbol,
                    series_by_source,
                    backfills_by_source,
                    catalog,
                    depth + 1,
                ),
                BackfillSource::Portfolio { .. } => {
                    backfills_by_source.get(&backfill.lookup_key()).cloned()
                }
            };
            if let Some(bf) = bf_bars
                && let Some((stitched, _)) = stitch_pre_inception_bars(
                    &series.bars,
                    &bf,
                    backfill.fee_drag_bps,
                    &backfill.boundary,
                )
            {
                return Some(stitched);
            }
            Some(series.bars.clone())
        }
        PriceSource::Live { backfill: None, .. } => Some(series.bars.clone()),
    }
}

/// Simulates a [`Portfolio`] up through `max_end_date` to produce pre-inception daily bars using
/// [`AssetCatalog::default`].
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

/// Simulates a [`Portfolio`] up through `max_end_date` using an explicit [`AssetCatalog`].
#[must_use]
pub fn synthesize_portfolio_bars_with_catalog(
    spec: Portfolio,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<String, Vec<DailyBar>>,
    max_end_date: Option<&str>,
    catalog: &AssetCatalog,
) -> Option<Vec<DailyBar>> {
    let leaf_tickers = spec.leaf_tickers();

    let mut sub_bars = HashMap::with_capacity(leaf_tickers.len());
    for ticker in &leaf_tickers {
        let full_bars =
            resolve_ticker_bars_recursive(ticker, series_by_source, stored_backfills, catalog, 0)?;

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

    let irx_bars = series_by_source
        .get(RISK_FREE_RATE_TICKER)
        .map(|(series, _)| series.bars.as_slice());
    let rf_schedule = RiskFreeSchedule::from_rate(RiskFreeRate::Historical, irx_bars);
    let sub_market_data = MarketData::from_bars(sub_bars);

    let req = BacktestRequest {
        portfolio: spec.clone(),
        initial_capital: 10_000.0,
        risk_free_rate: RiskFreeRate::Historical,
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: None,
        end_date: max_end_date.map(str::to_string),
        price_feeds: std::collections::BTreeMap::new(),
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

fn populate_ticker_backfills(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &mut HashMap<String, Vec<DailyBar>>,
    catalog: &AssetCatalog,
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
        let key = backfill.lookup_key();
        if backfills_by_source.contains_key(&key) || !scheduled.insert(key.clone()) {
            continue;
        }

        if let Some(bars) =
            resolve_ticker_bars_recursive(symbol, series_by_source, backfills_by_source, catalog, 0)
        {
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

        let key = backfill.lookup_key();
        let BackfillSource::Portfolio { portfolio } = backfill.source else {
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

        if let Some(synthesized) = synthesize_portfolio_bars_with_catalog(
            *portfolio,
            series_by_source,
            backfills_by_source,
            splice_cutoff,
            catalog,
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
    populate_ticker_backfills(
        logical_tickers,
        &series_by_source,
        &mut backfills_by_source,
        catalog,
    );
    populate_synthetic_backfills(
        logical_tickers,
        &series_by_source,
        &mut backfills_by_source,
        catalog,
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
