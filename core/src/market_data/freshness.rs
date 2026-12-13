//! Append-only daily bar freshness checks, tail-refresh overlap windows, and corporate-action
//! split/dividend splice verification.

use crate::backtest::RISK_FREE_RATE_TICKER;
use crate::models::{DailyBar, PriceSeries};
use crate::onchain::{parse_canonical_onchain, parse_defillama_coingecko_id};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Weekday};
use std::collections::HashMap;

/// Minimum elapsed seconds between tail-refresh attempts for the same symbol (prevents repeated
/// upstream fetches on US market holidays when no newer daily bar exists yet).
pub const MIN_REFRESH_COOLDOWN_SECS: i64 = 6 * 60 * 60; // 6 hours
/// Overlap window (in calendar days) fetched before `cached.last_date` so tail refresh can verify
/// split invariance and anchor `adj_close` chaining across ex-dividend dates.
const TAIL_OVERLAP_DAYS: i64 = 7;
/// Relative tolerance on overlapping `close` prices before assuming a retroactive stock split.
const SPLIT_OVERLAP_REL_TOLERANCE: f64 = 0.005;

/// Controls whether [`super::MarketData::load_with_policy`] refreshes stale cached entries
/// incrementally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshnessPolicy {
    /// Serve cached entries without checking staleness or making upstream tail-refresh calls.
    CacheOnly,
    /// When a cached entry is older than the latest completed market session (past cooldown),
    /// fetch only the missing tail via [`super::PriceApi::fetch_range`] and append new bars.
    AppendIfStale,
}

/// Returns the latest expected completed daily bar date (`YYYY-MM-DD`) at `now_unix_secs`.
#[must_use]
pub fn expected_latest_session_date(symbol: &str, now_unix_secs: i64) -> Option<String> {
    let dt = DateTime::from_timestamp(now_unix_secs, 0)?;
    let today = dt.date_naive();
    let is_crypto_24_7 = symbol.ends_with("-USD")
        || symbol.ends_with("-usd")
        || parse_canonical_onchain(symbol).is_some()
        || parse_defillama_coingecko_id(symbol).is_some();

    let expected = if is_crypto_24_7 {
        today - Duration::days(1)
    } else {
        match dt.weekday() {
            Weekday::Sat => today - Duration::days(1),
            Weekday::Sun => today - Duration::days(2),
            Weekday::Mon if dt.hour() < 22 => today - Duration::days(3),
            _ if dt.hour() < 22 => today - Duration::days(1),
            _ => today,
        }
    };
    Some(expected.format("%Y-%m-%d").to_string())
}

/// Returns `Some(overlap_period1_unix_secs)` if `series` should be incrementally tail-refreshed
/// at `now_unix_secs`, or `None` if it is already up to date, within cooldown, or a static index.
#[must_use]
pub fn tail_refresh_start_ts(series: &PriceSeries, now_unix_secs: i64) -> Option<i64> {
    let symbol = series.metadata.symbol.as_str();
    if symbol.starts_with("IDX-") || series.bars.is_empty() {
        return None;
    }
    if series.metadata.last_synced_at > 0
        && now_unix_secs.saturating_sub(series.metadata.last_synced_at) < MIN_REFRESH_COOLDOWN_SECS
    {
        return None;
    }
    let last_date_str = series
        .metadata
        .last_date
        .as_deref()
        .or_else(|| series.bars.last().map(|b| b.date.as_str()))?;
    let expected = expected_latest_session_date(symbol, now_unix_secs)?;
    if last_date_str >= expected.as_str() {
        return None;
    }
    let last_date = NaiveDate::parse_from_str(last_date_str, "%Y-%m-%d").ok()?;
    let overlap_date = last_date - Duration::days(TAIL_OVERLAP_DAYS);
    let overlap_ts = overlap_date.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
    Some(overlap_ts.max(0))
}

/// Outcome of attempting to splice a tail fetch onto an existing cached [`PriceSeries`].
#[derive(Debug)]
pub enum TailMergeOutcome {
    /// Tail fetch contained no bars strictly newer than the cached series (e.g. market holiday).
    UpToDate,
    /// Tail bars were appended cleanly without mutating any historical bar.
    Appended(PriceSeries),
    /// A retroactive stock split or price revision was detected on the overlap window; caller
    /// should fall back to [`super::PriceApi::fetch_full_history`].
    NeedsFullRefetch,
}

/// Pure, append-only splice of an incremental `tail` fetch onto a `cached` [`PriceSeries`].
#[must_use]
pub fn merge_tail_bars(cached: &PriceSeries, tail: &PriceSeries) -> TailMergeOutcome {
    let Some(cached_last) = cached.bars.last() else {
        return TailMergeOutcome::NeedsFullRefetch;
    };
    let cached_last_date = cached_last.date.as_str();
    let symbol = cached.metadata.symbol.as_str();
    let is_yield_index = symbol.eq_ignore_ascii_case(RISK_FREE_RATE_TICKER);
    let is_onchain = parse_canonical_onchain(symbol).is_some();

    if tail
        .splits
        .iter()
        .any(|s| s.date.as_str() > cached_last_date)
    {
        return TailMergeOutcome::NeedsFullRefetch;
    }

    let cached_by_date: HashMap<&str, &DailyBar> =
        cached.bars.iter().map(|b| (b.date.as_str(), b)).collect();

    let mut latest_overlap: Option<(&DailyBar, &DailyBar)> = None;
    for tail_bar in &tail.bars {
        if let Some(&cached_bar) = cached_by_date.get(tail_bar.date.as_str()) {
            if !is_yield_index && !is_onchain && cached_bar.close > 0.0 {
                let rel_diff = (tail_bar.close - cached_bar.close).abs() / cached_bar.close;
                if rel_diff > SPLIT_OVERLAP_REL_TOLERANCE {
                    return TailMergeOutcome::NeedsFullRefetch;
                }
            }
            latest_overlap = Some((cached_bar, tail_bar));
        }
    }

    let newer_bars: Vec<&DailyBar> = tail
        .bars
        .iter()
        .filter(|b| b.date.as_str() > cached_last_date)
        .collect();
    if newer_bars.is_empty() {
        return TailMergeOutcome::UpToDate;
    }

    let adj_scale = if is_yield_index || is_onchain {
        1.0
    } else {
        let Some((cached_anchor, tail_anchor)) = latest_overlap else {
            return TailMergeOutcome::NeedsFullRefetch;
        };
        if cached_anchor.adj_close <= 0.0
            || tail_anchor.adj_close <= 0.0
            || !cached_anchor.adj_close.is_finite()
            || !tail_anchor.adj_close.is_finite()
        {
            return TailMergeOutcome::NeedsFullRefetch;
        }
        cached_anchor.adj_close / tail_anchor.adj_close
    };

    let mut merged_bars = Vec::with_capacity(cached.bars.len() + newer_bars.len());
    merged_bars.extend_from_slice(&cached.bars);
    for bar in newer_bars {
        merged_bars.push(DailyBar {
            date: bar.date.clone(),
            close: bar.close,
            adj_close: bar.adj_close * adj_scale,
        });
    }

    let mut merged_divs = cached.dividends.clone();
    merged_divs.extend(
        tail.dividends
            .iter()
            .filter(|d| d.date.as_str() > cached_last_date)
            .cloned(),
    );
    let mut merged_splits = cached.splits.clone();
    merged_splits.extend(
        tail.splits
            .iter()
            .filter(|s| s.date.as_str() > cached_last_date)
            .cloned(),
    );

    let name = cached
        .metadata
        .name
        .clone()
        .or_else(|| tail.metadata.name.clone());
    let currency = cached
        .metadata
        .currency
        .clone()
        .or_else(|| tail.metadata.currency.clone());

    let coingecko_id = cached
        .metadata
        .coingecko_id
        .clone()
        .or_else(|| tail.metadata.coingecko_id.clone());

    let mut appended = PriceSeries::with_events(
        symbol,
        name,
        currency,
        merged_bars,
        merged_divs,
        merged_splits,
        cached.metadata.last_synced_at,
    );
    appended.metadata.coingecko_id = coingecko_id;
    TailMergeOutcome::Appended(appended)
}
