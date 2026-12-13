//! Pre-inception index stitching, synthetic portfolio backfill simulation, and logical-to-source
//! [`MarketData`] assembly parameterized by an injected [`AssetCatalog`].

use super::source::{Backfill, BackfillSource, PriceSource, SpliceBoundary};
use super::{DataStore, MarketData};
use crate::backtest::{
    RISK_FREE_RATE_TICKER, RiskFreeSchedule, run_portfolio_backtest_with_catalog,
};
use crate::catalog::AssetCatalog;
use crate::error::MarketDataError;
use crate::models::{BacktestRequest, DailyBar, DataOrigin, PriceSeries, RiskFreeRate};
use crate::portfolio::Portfolio;
use chrono::NaiveDate;
use futures_util::future::join_all;
use std::collections::{HashMap, HashSet};

pub(super) fn deduplicated_source_symbols(
    logical_tickers: &[String],
    catalog: &AssetCatalog,
) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        let source = catalog.resolve_price_source(ticker);
        let primary = source.primary_symbol();
        if seen.insert(primary.to_string()) {
            out.push(primary.to_string());
        }
        if let PriceSource::Live {
            backfill:
                Some(Backfill {
                    source: BackfillSource::Portfolio(portfolio),
                    ..
                }),
            ..
        } = source
        {
            for leaf in portfolio.leaf_tickers() {
                let leaf_primary = catalog
                    .resolve_price_source(&leaf)
                    .primary_symbol()
                    .to_string();
                if seen.insert(leaf_primary.clone()) {
                    out.push(leaf_primary);
                }
            }
            if seen.insert(RISK_FREE_RATE_TICKER.to_string()) {
                out.push(RISK_FREE_RATE_TICKER.to_string());
            }
        }
    }
    out
}

pub(super) fn deduplicated_backfill_symbols(
    logical_tickers: &[String],
    catalog: &AssetCatalog,
) -> Vec<&'static str> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ticker in logical_tickers {
        let source = catalog.resolve_price_source(ticker);
        if let Some(sym) = source.stored_index_symbol()
            && seen.insert(sym)
        {
            out.push(sym);
        }
        if let PriceSource::Live {
            backfill:
                Some(Backfill {
                    source: BackfillSource::Portfolio(portfolio),
                    ..
                }),
            ..
        } = source
        {
            for leaf in portfolio.leaf_tickers() {
                if let Some(sym) = catalog.resolve_price_source(&leaf).stored_index_symbol()
                    && seen.insert(sym)
                {
                    out.push(sym);
                }
            }
        }
    }
    out
}

fn is_valid_price_bar(bar: &DailyBar) -> bool {
    bar.close.is_finite() && bar.adj_close.is_finite() && bar.close > 0.0 && bar.adj_close > 0.0
}

/// Stitches pre-inception historical index bars onto the front of `live_bars` at `boundary`.
#[must_use]
pub fn stitch_pre_inception_bars(
    live_bars: &[DailyBar],
    backfill_bars: &[DailyBar],
    fee_drag_bps: f64,
    boundary: SpliceBoundary,
) -> Option<(Vec<DailyBar>, String)> {
    let live_tail: &[DailyBar] = match boundary {
        SpliceBoundary::LiveInception => live_bars,
        SpliceBoundary::BeforeDate(cutoff) => {
            let start_idx = live_bars.partition_point(|b| b.date.as_str() < cutoff);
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
) -> Result<HashMap<&'static str, Vec<DailyBar>>, MarketDataError> {
    let backfill_symbols = deduplicated_backfill_symbols(logical_tickers, catalog);
    if backfill_symbols.is_empty() {
        return Ok(HashMap::new());
    }
    let tasks = backfill_symbols.into_iter().map(|sym| async move {
        let res = store.ticker(sym).await;
        (sym, res)
    });
    let results = join_all(tasks).await;

    let mut by_source = HashMap::with_capacity(results.len());
    for (sym, res) in results {
        if let Some(entry) = res?
            && !entry.bars.is_empty()
        {
            by_source.insert(sym, entry.bars);
        }
    }
    Ok(by_source)
}

/// Simulates a [`Portfolio`] up through `max_end_date` to produce pre-inception daily bars using
/// [`AssetCatalog::default`].
#[must_use]
pub fn synthesize_portfolio_bars(
    spec: Portfolio,
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    stored_backfills: &HashMap<&'static str, Vec<DailyBar>>,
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
    stored_backfills: &HashMap<&'static str, Vec<DailyBar>>,
    max_end_date: Option<&str>,
    catalog: &AssetCatalog,
) -> Option<Vec<DailyBar>> {
    let leaf_tickers = spec.leaf_tickers();

    let mut sub_bars = HashMap::with_capacity(leaf_tickers.len());
    for ticker in &leaf_tickers {
        let leaf_source = catalog.resolve_price_source(ticker);
        let (series, _) = series_by_source.get(leaf_source.primary_symbol())?;

        let maybe_stitched = match leaf_source {
            PriceSource::Live {
                backfill:
                    Some(Backfill {
                        source: BackfillSource::StoredIndex(idx_sym),
                        fee_drag_bps,
                        boundary,
                        ..
                    }),
                ..
            } => stored_backfills.get(idx_sym).and_then(|bf_bars| {
                stitch_pre_inception_bars(&series.bars, bf_bars, fee_drag_bps, boundary)
                    .map(|(stitched, _)| stitched)
            }),
            _ => None,
        };
        let full_bars = maybe_stitched.as_deref().unwrap_or(series.bars.as_slice());

        let slice = match max_end_date {
            Some(cutoff) => {
                let end = full_bars.partition_point(|b| b.date.as_str() <= cutoff);
                &full_bars[..end]
            }
            None => full_bars,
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

fn populate_synthetic_backfills(
    logical_tickers: &[String],
    series_by_source: &HashMap<String, (PriceSeries, DataOrigin)>,
    backfills_by_source: &mut HashMap<&'static str, Vec<DailyBar>>,
    catalog: &AssetCatalog,
) {
    let mut synthesized_entries: Vec<(&'static str, Vec<DailyBar>)> = Vec::new();
    let mut scheduled: HashSet<&'static str> = HashSet::new();

    for ticker in logical_tickers {
        let PriceSource::Live {
            symbol,
            backfill: Some(backfill),
        } = catalog.resolve_price_source(ticker)
        else {
            continue;
        };

        let key = backfill.lookup_key();
        let BackfillSource::Portfolio(portfolio) = backfill.source else {
            continue;
        };
        if backfills_by_source.contains_key(key) || !scheduled.insert(key) {
            continue;
        }

        let splice_cutoff = match backfill.boundary {
            SpliceBoundary::BeforeDate(cutoff) => Some(cutoff),
            SpliceBoundary::LiveInception => series_by_source
                .get(symbol)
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
    mut series_by_source: HashMap<String, (PriceSeries, DataOrigin)>,
    mut backfills_by_source: HashMap<&'static str, Vec<DailyBar>>,
    catalog: &AssetCatalog,
) -> MarketData {
    populate_synthetic_backfills(
        logical_tickers,
        &series_by_source,
        &mut backfills_by_source,
        catalog,
    );

    let mut remaining_uses: HashMap<&str, usize> = HashMap::with_capacity(series_by_source.len());
    for ticker in logical_tickers {
        let primary = catalog.resolve_price_source(ticker).primary_symbol();
        *remaining_uses.entry(primary).or_insert(0) += 1;
    }

    let mut bars_by_ticker = HashMap::with_capacity(logical_tickers.len());
    let mut coverage_by_ticker = HashMap::with_capacity(logical_tickers.len());
    for ticker in logical_tickers {
        let source = catalog.resolve_price_source(ticker);
        let primary_sym = source.primary_symbol();
        let uses_left = remaining_uses
            .get_mut(primary_sym)
            .map(|c| {
                *c = c.saturating_sub(1);
                *c
            })
            .unwrap_or(0);

        let entry_opt = if uses_left == 0 {
            series_by_source.remove(primary_sym)
        } else {
            series_by_source.get(primary_sym).cloned()
        };

        if let Some((series, origin)) = entry_opt {
            let (bars, coverage) = source.materialize(ticker, series, origin, &backfills_by_source);
            coverage_by_ticker.insert(ticker.clone(), coverage);
            bars_by_ticker.insert(ticker.clone(), bars);
        }
    }
    MarketData {
        bars_by_ticker,
        coverage_by_ticker,
    }
}
