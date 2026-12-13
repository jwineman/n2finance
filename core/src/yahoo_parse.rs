//! Yahoo Finance v8 chart query builders, ticker normalization, and JSON response parsing.

use chrono::DateTime;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

use crate::error::ParseError;
use crate::models::{DailyBar, DividendEvent, PriceSeries, SplitEvent};
use crate::onchain::{parse_defillama_input, parse_onchain_input};

pub const YAHOO_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
pub const YAHOO_HOSTS: [&str; 2] = ["query1.finance.yahoo.com", "query2.finance.yahoo.com"];

#[derive(Debug, Deserialize)]
struct YahooChartResponse {
    chart: YahooChartBody,
}

#[derive(Debug, Deserialize)]
struct YahooChartBody {
    result: Option<Vec<YahooChartResult>>,
    error: Option<YahooChartError>,
}

#[derive(Debug, Deserialize)]
struct YahooChartError {
    code: Option<String>,
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YahooChartResult {
    meta: YahooChartMeta,
    timestamp: Option<Vec<i64>>,
    indicators: YahooIndicators,
    #[serde(default)]
    events: Option<YahooChartEvents>,
}

#[derive(Debug, Deserialize)]
struct YahooChartEvents {
    #[serde(default)]
    dividends: Option<HashMap<String, YahooDividendEvent>>,
    #[serde(default)]
    splits: Option<HashMap<String, YahooSplitEvent>>,
}

#[derive(Debug, Deserialize)]
struct YahooDividendEvent {
    amount: Option<f64>,
    date: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct YahooSplitEvent {
    numerator: Option<f64>,
    denominator: Option<f64>,
    date: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct YahooChartMeta {
    #[serde(rename = "shortName")]
    short_name: Option<String>,
    #[serde(rename = "longName")]
    long_name: Option<String>,
    currency: Option<String>,
    gmtoffset: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct YahooIndicators {
    quote: Option<Vec<YahooQuote>>,
    adjclose: Option<Vec<YahooAdjClose>>,
}

#[derive(Debug, Deserialize)]
struct YahooQuote {
    close: Option<Vec<Option<f64>>>,
}

#[derive(Debug, Deserialize)]
struct YahooAdjClose {
    adjclose: Option<Vec<Option<f64>>>,
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Normalizes and validates a user-supplied ticker symbol or on-chain asset identifier.
///
/// Accepts traditional Yahoo symbols (`[A-Z0-9.\-^]{1,16}`), canonical `{network}:{address}`
/// on-chain identifiers (e.g. `base:0x...`, `solana:...`, `robinhood:0x...`), and pasted
/// DexScreener / GeckoTerminal URLs.
///
/// # Errors
/// Returns [`ParseError::InvalidTicker`] if empty, malformed, longer than 16 characters (for
/// traditional tickers), containing `..`, or using the reserved internal `IDX-` prefix, and
/// [`ParseError::UnsupportedTickerChars`] if characters fall outside `[A-Z0-9.\-^]`.
pub fn normalize_ticker(raw: &str) -> Result<String, ParseError> {
    if let Some(dl_res) = parse_defillama_input(raw) {
        return dl_res;
    }
    if let Some(onchain_res) = parse_onchain_input(raw) {
        return onchain_res.map(|asset| asset.canonical_id());
    }

    let cleaned = raw.trim().to_uppercase();
    let preview = truncate_utf8(raw.trim(), 32);
    if cleaned.is_empty()
        || cleaned.len() > 16
        || cleaned == "."
        || cleaned.contains("..")
        || cleaned.starts_with("IDX-")
    {
        return Err(ParseError::InvalidTicker { input: preview });
    }
    let mut chars = cleaned.chars();
    let first_ok = match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => true,
        Some('^') => chars.next().is_some_and(|c| c.is_ascii_alphanumeric()),
        _ => false,
    };
    if !first_ok
        || !cleaned
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '^')
    {
        return Err(ParseError::UnsupportedTickerChars { ticker: cleaned });
    }
    Ok(cleaned)
}

pub fn sanitize_metadata(s: &str, max_bytes: usize) -> String {
    let cleaned: String = s.trim().chars().filter(|c| !c.is_control()).collect();
    truncate_utf8(&cleaned, max_bytes)
}

/// Builds the query string for a full daily history fetch from epoch through `now_ts + 1 day`,
/// including sparse dividend and split corporate-action events (`events=div,split`).
#[must_use]
pub fn build_full_history_query(now_ts: i64) -> String {
    build_range_history_query(0, now_ts)
}

/// Builds the query string for an incremental daily history fetch from `period1_ts` through
/// `now_ts + 1 day`, including sparse dividend and split corporate-action events.
#[must_use]
pub fn build_range_history_query(period1_ts: i64, now_ts: i64) -> String {
    let period1 = period1_ts.max(0);
    let period2 = now_ts.saturating_add(86_400);
    format!(
        "period1={period1}&period2={period2}&interval=1d&includeAdjustedClose=true&events=div,split"
    )
}

/// Parses a Yahoo Finance v8 `/chart/{symbol}` JSON response into deduplicated daily bars.
///
/// # Errors
/// Returns a [`ParseError`] if JSON deserialization fails, Yahoo reports an error, or no valid bars exist.
pub fn parse_yahoo_chart_json(symbol: &str, body: &str) -> Result<PriceSeries, ParseError> {
    let payload: YahooChartResponse =
        serde_json::from_str(body).map_err(|source| ParseError::InvalidJson {
            symbol: symbol.to_string(),
            source,
        })?;

    if let Some(err) = payload.chart.error {
        let detail = err
            .description
            .or(err.code)
            .unwrap_or_else(|| "Unknown Yahoo Finance error".to_string());
        return Err(ParseError::UpstreamError {
            symbol: symbol.to_string(),
            detail,
        });
    }

    let Some(mut results) = payload.chart.result else {
        return Err(ParseError::EmptyChart {
            symbol: symbol.to_string(),
        });
    };
    if results.is_empty() {
        return Err(ParseError::EmptyChart {
            symbol: symbol.to_string(),
        });
    }

    let result = results.remove(0);
    // Cap metadata strings and strip control characters so serialized TickerMetadata stays safely within Cloudflare KV's 1 KiB metadata limit.
    let name = result
        .meta
        .long_name
        .or(result.meta.short_name)
        .map(|s| sanitize_metadata(&s, 160));
    let currency = result.meta.currency.map(|s| sanitize_metadata(&s, 16));
    let gmtoffset = result.meta.gmtoffset.unwrap_or(0);

    let timestamps = result.timestamp.unwrap_or_default();
    let closes = result
        .indicators
        .quote
        .and_then(|mut q| {
            if q.is_empty() {
                None
            } else {
                q.remove(0).close
            }
        })
        .unwrap_or_default();
    let adj_closes = result
        .indicators
        .adjclose
        .and_then(|mut a| {
            if a.is_empty() {
                None
            } else {
                a.remove(0).adjclose
            }
        })
        .unwrap_or_default();

    let is_yield_index = symbol.eq_ignore_ascii_case("^IRX");
    let mut by_date: BTreeMap<String, DailyBar> = BTreeMap::new();
    for (idx, ts) in timestamps.iter().enumerate() {
        let close_opt = closes.get(idx).and_then(|v| *v);
        let adj_opt = adj_closes.get(idx).and_then(|v| *v).or(close_opt);

        let (Some(close), Some(adj_close)) = (close_opt, adj_opt) else {
            continue;
        };
        let valid_value = if is_yield_index {
            close.is_finite()
                && adj_close.is_finite()
                && (-5.0..=50.0).contains(&close)
                && (-5.0..=50.0).contains(&adj_close)
        } else {
            close.is_finite() && adj_close.is_finite() && close > 0.0 && adj_close > 0.0
        };
        if !valid_value {
            continue;
        }

        let local_ts = ts.saturating_add(gmtoffset);
        let Some(dt) = DateTime::from_timestamp(local_ts, 0) else {
            continue;
        };
        let date_str = dt.format("%Y-%m-%d").to_string();
        by_date.insert(
            date_str.clone(),
            DailyBar {
                date: date_str,
                close,
                adj_close,
            },
        );
    }

    let bars: Vec<DailyBar> = by_date.into_values().collect();
    if bars.is_empty() {
        return Err(ParseError::NoValidPrices {
            symbol: symbol.to_string(),
        });
    }

    let mut divs_by_date: BTreeMap<String, f64> = BTreeMap::new();
    let mut splits_by_date: BTreeMap<String, SplitEvent> = BTreeMap::new();
    if let Some(events) = result.events {
        if let Some(dividends) = events.dividends {
            for ev in dividends.into_values() {
                let (Some(ts), Some(amount)) = (ev.date, ev.amount) else {
                    continue;
                };
                if !amount.is_finite() || amount <= 0.0 {
                    continue;
                }
                let local_ts = ts.saturating_add(gmtoffset);
                if let Some(dt) = DateTime::from_timestamp(local_ts, 0) {
                    let date = dt.format("%Y-%m-%d").to_string();
                    *divs_by_date.entry(date).or_insert(0.0) += amount;
                }
            }
        }
        if let Some(splits) = events.splits {
            for ev in splits.into_values() {
                let (Some(ts), Some(num), Some(den)) = (ev.date, ev.numerator, ev.denominator)
                else {
                    continue;
                };
                if !num.is_finite() || !den.is_finite() || num <= 0.0 || den <= 0.0 {
                    continue;
                }
                let local_ts = ts.saturating_add(gmtoffset);
                if let Some(dt) = DateTime::from_timestamp(local_ts, 0) {
                    let date = dt.format("%Y-%m-%d").to_string();
                    splits_by_date.insert(
                        date.clone(),
                        SplitEvent {
                            date,
                            numerator: num,
                            denominator: den,
                        },
                    );
                }
            }
        }
    }

    let dividends: Vec<DividendEvent> = divs_by_date
        .into_iter()
        .map(|(date, amount)| DividendEvent { date, amount })
        .collect();
    let splits: Vec<SplitEvent> = splits_by_date.into_values().collect();

    Ok(PriceSeries::with_events(
        symbol, name, currency, bars, dividends, splits, 0,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dot_segments_and_invalid_tickers() {
        assert!(normalize_ticker(".").is_err());
        assert!(normalize_ticker("..").is_err());
        assert!(normalize_ticker("A..B").is_err());
        assert!(normalize_ticker("-SPY").is_err());
        assert!(normalize_ticker("^").is_err());
        assert_eq!(normalize_ticker("brk.b").unwrap(), "BRK.B");
        assert_eq!(normalize_ticker("^gspc").unwrap(), "^GSPC");
        assert_eq!(normalize_ticker("btc-usd").unwrap(), "BTC-USD");
    }

    #[test]
    fn strips_control_characters_from_metadata_before_truncating() {
        let payload = r#"{
            "chart": {
                "result": [{
                    "meta": {
                        "longName": "Test\u0000\u0007 ETF\nName",
                        "currency": "US\u001fD",
                        "gmtoffset": 0
                    },
                    "timestamp": [1704153600, 1704240000],
                    "indicators": {
                        "quote": [{"close": [100.0, 101.0]}],
                        "adjclose": [{"adjclose": [100.0, 101.0]}]
                    }
                }],
                "error": null
            }
        }"#;

        let parsed = parse_yahoo_chart_json("TEST", payload).unwrap();
        assert_eq!(parsed.metadata.name.as_deref(), Some("Test ETFName"));
        assert_eq!(parsed.metadata.currency.as_deref(), Some("USD"));
    }

    #[test]
    fn preserves_zero_and_small_negative_yield_prints_for_irx() {
        let payload = r#"{
            "chart": {
                "result": [{
                    "meta": {"longName": "13 Week Treasury Bill", "currency": "USD", "gmtoffset": 0},
                    "timestamp": [1584921600, 1585008000, 1585094400],
                    "indicators": {
                        "quote": [{"close": [0.0, -0.02, 0.05]}],
                        "adjclose": [{"adjclose": [0.0, -0.02, 0.05]}]
                    }
                }],
                "error": null
            }
        }"#;

        let irx = parse_yahoo_chart_json("^IRX", payload).expect("valid ^IRX");
        assert_eq!(irx.bars.len(), 3);
        assert!((irx.bars[0].adj_close - 0.0).abs() < 1e-9);
        assert!((irx.bars[1].adj_close + 0.02).abs() < 1e-9);
        assert!((irx.bars[2].adj_close - 0.05).abs() < 1e-9);

        // Regular price ticker still filters out <= 0 bars
        let equity = parse_yahoo_chart_json("SPY", payload).expect("valid SPY");
        assert_eq!(equity.bars.len(), 1);
    }

    #[test]
    fn rejects_reserved_internal_idx_prefix() {
        assert!(matches!(
            normalize_ticker("IDX-SGCTA"),
            Err(ParseError::InvalidTicker { .. })
        ));
        assert!(matches!(
            normalize_ticker(" idx-kf-ussv "),
            Err(ParseError::InvalidTicker { .. })
        ));
        assert_eq!(normalize_ticker("DBMF").expect("valid ETF"), "DBMF");
    }

    #[test]
    fn parses_yahoo_dividend_and_split_events_and_builds_range_query() {
        let query = build_range_history_query(1_700_000_000, 1_705_000_000);
        assert!(query.contains("period1=1700000000"));
        assert!(query.contains("events=div,split"));

        let payload = r#"{
            "chart": {
                "result": [{
                    "meta": {"longName": "Apple Inc.", "currency": "USD", "gmtoffset": 0},
                    "timestamp": [1704153600, 1704240000],
                    "indicators": {
                        "quote": [{"close": [100.0, 98.0]}],
                        "adjclose": [{"adjclose": [98.0, 98.0]}]
                    },
                    "events": {
                        "dividends": {
                            "1704240000": { "amount": 2.0, "date": 1704240000 }
                        },
                        "splits": {
                            "1704240000": { "numerator": 4.0, "denominator": 1.0, "date": 1704240000 }
                        }
                    }
                }],
                "error": null
            }
        }"#;

        let parsed = parse_yahoo_chart_json("AAPL", payload).unwrap();
        assert_eq!(parsed.dividends.len(), 1);
        assert_eq!(parsed.dividends[0].date, "2024-01-03");
        assert!((parsed.dividends[0].amount - 2.0).abs() < 1e-9);
        assert_eq!(parsed.splits.len(), 1);
        assert_eq!(parsed.splits[0].date, "2024-01-03");
        assert!((parsed.splits[0].numerator - 4.0).abs() < 1e-9);
        assert!((parsed.splits[0].denominator - 1.0).abs() < 1e-9);
    }
}
