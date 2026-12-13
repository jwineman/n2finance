//! Shareable URL (`?d=` compressed v1 plus legacy `?data=` / `?series=`) parser and Open Graph
//! metadata helpers.
//!
//! Decodes the exact compact Base64url format emitted by `frontend/src/lib/chartUrlState.ts`
//! so the Cloudflare Worker can render server-side Open Graph chart thumbnails and dynamic
//! link-preview `<meta>` tags without executing client JavaScript.

use backtester_core::backtest::{self, RISK_FREE_RATE_TICKER};
use backtester_core::benchmarks::{benchmark_label, default_benchmark_tickers};
use backtester_core::error::BacktestError;
use backtester_core::models::{AllocationInput, BacktestRequest, RiskFreeRate};
use backtester_core::portfolio::{MAX_PORTFOLIO_STRATEGIES, Portfolio};
use backtester_core::strategy::{
    CashFlowDirection, DcaFrequency, LeverageMode, RebalanceCadence, RebalanceSchedule, Strategy,
};
use backtester_core::yahoo_parse::normalize_ticker;
use base64::Engine;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use serde::Deserialize;
use std::collections::HashSet;

/// Maximum accepted raw query string length for OG thumbnail / meta parsing.
pub const MAX_OG_QUERY_BYTES: usize = 16 * 1024;
/// Maximum decompressed JSON byte size for a compressed `?d=` share payload (zip-bomb cap).
pub const MAX_DECOMPRESSED_SHARE_BYTES: usize = 32 * 1024;
/// Maximum number of custom portfolios decoded from a single shared URL for OG rendering.
pub const MAX_OG_CUSTOM_PORTFOLIOS: usize = 6;
/// Maximum number of benchmark tickers decoded from a single shared URL for OG rendering.
const MAX_OG_BENCHMARKS: usize = 4;
/// Maximum length of one `c:<base64url>` token.
const MAX_CUSTOM_TOKEN_CHARS: usize = 8192;
const CUSTOM_TOKEN_PREFIX: &str = "c:";
/// "Close enough to a whole number" cutoff (one millionth) used when formatting numbers in
/// short chart labels so `2.0000000000000004` displays cleanly as `2x` instead of `2.00x`.
const WHOLE_NUMBER_EPSILON: f64 = 1e-6;

/// Chart Y-axis scale parsed from `?scale=log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartScale {
    Linear,
    Log,
}

/// One validated custom backtest decoded from a URL share token.
#[derive(Debug, Clone)]
pub struct CustomBacktest {
    pub display_name: String,
    pub portfolio: Portfolio,
    pub initial_capital: f64,
    pub risk_free_rate: RiskFreeRate,
}

impl CustomBacktest {
    /// Builds a full-history, single-portfolio [`BacktestRequest`] suitable for chart rendering.
    #[must_use]
    pub fn to_full_history_request(&self) -> BacktestRequest {
        BacktestRequest {
            portfolio: self.portfolio.clone(),
            initial_capital: self.initial_capital,
            risk_free_rate: self.risk_free_rate,
            align_to_benchmarks: false,
            include_benchmarks: false,
            start_date: None,
            end_date: None,
            price_feeds: std::collections::BTreeMap::new(),
        }
    }
}

/// Parsed chart URL state for Open Graph rendering and metadata generation.
#[derive(Debug, Clone)]
pub struct ChartQuery {
    pub built_in_benchmarks: Vec<String>,
    pub custom_backtests: Vec<CustomBacktest>,
    pub scale: ChartScale,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    /// Strategy filter label enabled on the chart (`sf`), e.g. `"Trend 21/126d Weekly"`.
    pub strategy_filter: Option<String>,
    /// Index into [`Self::custom_backtests`] of the backtest the chart had selected (`sel`).
    pub selected_custom: Option<usize>,
}

/// Open Graph & Twitter Card metadata for an HTML page response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OgMetadata {
    pub title: String,
    pub description: String,
    pub image_url: String,
    pub page_url: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Deserialize)]
struct CompactCustomPortfolioPayload {
    n: String,
    #[serde(default)]
    a: Vec<(String, f64)>,
    #[serde(default)]
    r: Option<f64>,
    #[serde(default)]
    c: Option<f64>,
    #[serde(default)]
    f: Option<f64>,
    #[serde(default)]
    s: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    p: Option<Portfolio>,
    #[serde(default)]
    ns: Option<Vec<Strategy>>,
    #[serde(default)]
    o: Option<Vec<Strategy>>,
}

#[derive(Debug, Deserialize)]
struct CompressedShareEnvelope {
    #[serde(default)]
    v: u8,
    #[serde(default)]
    b: Vec<String>,
    #[serde(default)]
    c: Vec<CompactCustomPortfolioPayload>,
    #[serde(default)]
    l: bool,
    #[serde(default)]
    s: Option<String>,
    #[serde(default)]
    e: Option<String>,
    /// Selected series: built-in ticker (string) or 0-based index into `c` (number).
    #[serde(default)]
    sel: Option<serde_json::Value>,
    /// Active chart strategy filter label.
    #[serde(default)]
    sf: Option<String>,
}

/// Maximum characters kept from a shared strategy filter label (mirrors the frontend).
const MAX_STRATEGY_FILTER_CHARS: usize = 120;

/// Trims, strips control characters, and caps a shared strategy filter label; `None` if blank.
fn sanitize_strategy_filter(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_STRATEGY_FILTER_CHARS)
        .collect();
    let cleaned = cleaned.trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

fn sanitize_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(48)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn format_compact_number(value: f64, decimals: usize) -> String {
    if (value - value.round()).abs() < WHOLE_NUMBER_EPSILON {
        format!("{:.0}", value.round())
    } else {
        format!("{value:.decimals$}")
    }
}

fn format_short_strategy_tag(spec: &Strategy) -> String {
    match spec {
        Strategy::Dca {
            direction,
            amount,
            frequency,
            ..
        } => {
            let amt = format!("${}", format_compact_number(*amount, 2));
            let prefix = match direction {
                CashFlowDirection::Withdraw => "-",
                CashFlowDirection::Contribute => "",
            };
            let freq = match frequency {
                DcaFrequency::Weekly => "week",
                DcaFrequency::Biweekly => "2wk",
                DcaFrequency::Monthly => "mo",
                DcaFrequency::Quarterly => "qtr",
            };
            format!("{prefix}{amt}/{freq}")
        }
        Strategy::DriftBandRebalance { threshold_pct, .. } => {
            format!("±{}% rebalance", format_compact_number(*threshold_pct, 1))
        }
        Strategy::TimeBasedRebalance { schedule, .. } => match schedule {
            RebalanceSchedule::Calendar {
                cadence: RebalanceCadence::Daily,
            } => "daily rebalance".to_string(),
            RebalanceSchedule::Calendar {
                cadence: RebalanceCadence::Monthly,
            } => "monthly rebalance".to_string(),
            RebalanceSchedule::Calendar {
                cadence: RebalanceCadence::Quarterly,
            } => "quarterly rebalance".to_string(),
            RebalanceSchedule::Calendar {
                cadence: RebalanceCadence::Yearly,
            } => "yearly rebalance".to_string(),
            RebalanceSchedule::Interval { interval_days, .. } => {
                format!("{interval_days}d rebalance")
            }
        },
        Strategy::RiskParity {
            vol_lookback_days, ..
        } => format!("RP {vol_lookback_days}d"),
        Strategy::TrendFollowing {
            fast_lookback_days,
            slow_lookback_days,
            cash_ticker,
            ..
        } => match cash_ticker {
            Some(ticker) if !ticker.trim().is_empty() => {
                format!("Trend {fast_lookback_days}/{slow_lookback_days}→{ticker}")
            }
            _ => format!("Trend {fast_lookback_days}/{slow_lookback_days}"),
        },
        Strategy::VolatilityTargeting { target_vol_pct, .. } => {
            format!("{}% vol", format_compact_number(*target_vol_pct, 1))
        }
        Strategy::Leverage { mode, .. } => match mode {
            LeverageMode::FixedRatio {
                target_leverage, ..
            } => format!("{}x lev", format_compact_number(*target_leverage, 2)),
            LeverageMode::FixedDebt { debt_amount, .. } => {
                format!("${} debt", format_compact_number(*debt_amount, 2))
            }
            LeverageMode::MaxLeverage { max_leverage } => {
                format!("max {}x lev", format_compact_number(*max_leverage, 2))
            }
        },
        Strategy::DividendReinvestment { policy, .. } => match policy {
            backtester_core::strategy::DividendPolicy::WaterFill => "Div Water-Fill".to_string(),
            backtester_core::strategy::DividendPolicy::Drip => "DRIP".to_string(),
        },
        Strategy::TaxDrag {
            short_term_rate_pct,
            long_term_rate_pct,
            dividend_rate_pct,
            ..
        } => {
            format!(
                "Tax {}/{}/{}%",
                format_compact_number(*short_term_rate_pct, 1),
                format_compact_number(*long_term_rate_pct, 1),
                format_compact_number(*dividend_rate_pct, 1),
            )
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SharePayloadFormat {
    CompactV1,
    LegacyToken,
}

fn format_display_name(base_name: &str, overlay_strategies: &[Strategy]) -> String {
    if overlay_strategies.is_empty() {
        return base_name.to_string();
    }
    let mut ordered: Vec<&Strategy> = overlay_strategies.iter().collect();
    ordered.sort_by_key(|s| s.phase());
    let suffix = ordered
        .into_iter()
        .map(format_short_strategy_tag)
        .collect::<Vec<_>>()
        .join(" ");
    if base_name
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
    {
        base_name.to_string()
    } else {
        format!("{base_name} {suffix}")
    }
}

fn decode_compact_payload(
    payload: CompactCustomPortfolioPayload,
    format: SharePayloadFormat,
) -> Option<CustomBacktest> {
    let base_name = sanitize_name(&payload.n)?;

    let allocations: Vec<AllocationInput> = payload
        .a
        .into_iter()
        .map(|(ticker, weight)| AllocationInput { ticker, weight })
        .collect();
    if allocations.is_empty() && payload.p.is_none() {
        return None;
    }

    if payload
        .o
        .as_ref()
        .is_some_and(|o| o.len() > MAX_PORTFOLIO_STRATEGIES)
        || payload
            .ns
            .as_ref()
            .is_some_and(|ns| ns.len() > MAX_PORTFOLIO_STRATEGIES)
    {
        return None;
    }

    let initial_capital = payload.c.unwrap_or(10_000.0);
    let risk_free_rate = match payload.f {
        Some(rate_pct) => RiskFreeRate::Fixed { rate_pct },
        None => RiskFreeRate::Historical,
    };
    let start_date = payload.s.filter(|s| is_iso_date(s));
    let end_date = payload.e.filter(|e| is_iso_date(e));

    let (portfolio, display_overlays) = match format {
        SharePayloadFormat::CompactV1 => {
            let overlays = payload.o.unwrap_or_default();
            if let Some(mut spec) = payload.p {
                spec.strategies.extend(overlays.iter().cloned());
                (spec, overlays)
            } else {
                let mut spec = Portfolio::from_flat(base_name.clone(), &allocations, None);
                if let Some(native) = payload.ns {
                    spec.strategies.extend(native);
                }
                if overlays.is_empty()
                    && spec.strategies.is_empty()
                    && let Some(thresh) = payload.r
                {
                    let drift = Strategy::DriftBandRebalance {
                        name: format!("Drift Band ±{thresh}%"),
                        threshold_pct: thresh,
                    };
                    spec.strategies.push(drift.clone());
                    (spec, vec![drift])
                } else {
                    spec.strategies.extend(overlays.iter().cloned());
                    (spec, overlays)
                }
            }
        }
        SharePayloadFormat::LegacyToken => {
            // Legacy `?data=` / `?series=` semantics:
            // - If `o` is explicitly present, `p.strategies` are native and `o` are user overlays.
            // - If legacy URL (`o` absent), treat root `p.strategies` (or `r`) as overlays.
            match (payload.p, payload.o) {
                (Some(mut spec), Some(overlays)) => {
                    spec.strategies.extend(overlays.iter().cloned());
                    (spec, overlays)
                }
                (Some(spec), None) => {
                    let mut overlays = spec.strategies.clone();
                    if overlays.is_empty()
                        && let Some(thresh) = payload.r
                    {
                        overlays.push(Strategy::DriftBandRebalance {
                            name: format!("Drift Band ±{thresh}%"),
                            threshold_pct: thresh,
                        });
                    }
                    (spec, overlays)
                }
                (None, Some(overlays)) => {
                    let mut spec = Portfolio::from_flat(base_name.clone(), &allocations, payload.r);
                    spec.strategies.extend(overlays.iter().cloned());
                    (spec, overlays)
                }
                (None, None) => {
                    let overlays = payload
                        .r
                        .map(|threshold_pct| {
                            vec![Strategy::DriftBandRebalance {
                                name: format!("Drift Band ±{threshold_pct}%"),
                                threshold_pct,
                            }]
                        })
                        .unwrap_or_default();
                    let spec = Portfolio::from_flat(base_name.clone(), &allocations, payload.r);
                    (spec, overlays)
                }
            }
        }
    };

    let request = BacktestRequest {
        portfolio,
        initial_capital,
        risk_free_rate,
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date,
        end_date,
        price_feeds: std::collections::BTreeMap::new(),
    };

    let validated_portfolio = backtest::validate_portfolio_request(&request).ok()?;
    let display_name = format_display_name(&base_name, &display_overlays);

    Some(CustomBacktest {
        display_name,
        portfolio: validated_portfolio,
        initial_capital,
        risk_free_rate,
    })
}

fn decode_custom_token(token: &str) -> Option<CustomBacktest> {
    if !token.starts_with(CUSTOM_TOKEN_PREFIX) || token.len() > MAX_CUSTOM_TOKEN_CHARS {
        return None;
    }
    let encoded = &token[CUSTOM_TOKEN_PREFIX.len()..];
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .or_else(|_| URL_SAFE.decode(encoded))
        .ok()?;
    let payload: CompactCustomPortfolioPayload = serde_json::from_slice(&bytes).ok()?;
    decode_compact_payload(payload, SharePayloadFormat::LegacyToken)
}

fn decode_compressed_share(encoded: &str) -> Option<ChartQuery> {
    if encoded.is_empty() || encoded.len() > MAX_OG_QUERY_BYTES {
        return None;
    }
    let compressed = URL_SAFE_NO_PAD
        .decode(encoded)
        .or_else(|_| URL_SAFE.decode(encoded))
        .ok()?;
    let json_bytes =
        decompress_to_vec_with_limit(&compressed, MAX_DECOMPRESSED_SHARE_BYTES).ok()?;
    let envelope: CompressedShareEnvelope = serde_json::from_slice(&json_bytes).ok()?;
    if envelope.v != 1 {
        return None;
    }

    let mut built_in_benchmarks = Vec::new();
    for ticker in envelope.b {
        if built_in_benchmarks.len() >= MAX_OG_BENCHMARKS {
            break;
        }
        if let Ok(norm) = normalize_ticker(&ticker)
            && norm != "PORTFOLIO"
            && !built_in_benchmarks.contains(&norm)
        {
            built_in_benchmarks.push(norm);
        }
    }

    let mut custom_backtests = Vec::new();
    // Original `c` index of each decoded backtest, so `sel` still points at the right one when
    // invalid entries were skipped.
    let mut original_indices = Vec::new();
    for (original_idx, item) in envelope.c.into_iter().enumerate() {
        if custom_backtests.len() >= MAX_OG_CUSTOM_PORTFOLIOS {
            break;
        }
        if let Some(bt) = decode_compact_payload(item, SharePayloadFormat::CompactV1) {
            custom_backtests.push(bt);
            original_indices.push(original_idx);
        }
    }
    let selected_custom = envelope
        .sel
        .as_ref()
        .and_then(serde_json::Value::as_u64)
        .and_then(|sel| original_indices.iter().position(|&orig| orig as u64 == sel));

    if built_in_benchmarks.is_empty() && custom_backtests.is_empty() {
        return None;
    }

    Some(ChartQuery {
        built_in_benchmarks,
        custom_backtests,
        scale: if envelope.l {
            ChartScale::Log
        } else {
            ChartScale::Linear
        },
        start_date: envelope.s.filter(|s| is_iso_date(s.trim())),
        end_date: envelope.e.filter(|e| is_iso_date(e.trim())),
        strategy_filter: envelope.sf.as_deref().and_then(sanitize_strategy_filter),
        selected_custom,
    })
}

fn is_recognized_query_key(key: &str) -> bool {
    matches!(key, "d" | "data" | "series" | "scale" | "start" | "end")
}

/// Retains only recognized share query parameters so social/analytics tracking parameters
/// (e.g. `fbclid`, `utm_*`, `ticks`) do not fragment `/api/og-chart.png` cache keys.
fn canonicalize_og_query(raw_query: &str) -> String {
    let query = raw_query.strip_prefix('?').unwrap_or(raw_query);
    if query.is_empty() || query.len() > MAX_OG_QUERY_BYTES {
        return String::new();
    }
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            if pair.is_empty() {
                return false;
            }
            let (k, _) = pair.split_once('=').unwrap_or((pair, ""));
            is_recognized_query_key(&percent_decode(k))
        })
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        format!("?{}", kept.join("&"))
    }
}

impl ChartQuery {
    /// Strict variant of [`Self::parse`] for `/api/og-chart.png`: rejects oversized queries,
    /// unrecognized or duplicate parameters, empty `&` segments, invalid scalar values, and
    /// conflicting payload keys (`d` alongside `data`/`series`) so cache-busting nonces cannot
    /// bypass public edge caching.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::Validation`] if the query exceeds [`MAX_OG_QUERY_BYTES`] or fails
    /// strict validation.
    pub fn parse_strict(raw_query: &str) -> Result<Self, BacktestError> {
        let query = raw_query.strip_prefix('?').unwrap_or(raw_query);
        if query.len() > MAX_OG_QUERY_BYTES {
            return Err(BacktestError::Validation(format!(
                "Query string exceeds {MAX_OG_QUERY_BYTES} bytes."
            )));
        }
        if !query.is_empty() {
            let mut seen_keys = HashSet::new();
            let mut has_d = false;
            let mut has_data = false;
            let mut has_series = false;

            for pair in query.split('&') {
                if pair.is_empty() {
                    return Err(BacktestError::Validation(
                        "Empty query parameter segment is not allowed.".to_string(),
                    ));
                }
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                let key = percent_decode(k);
                let val = percent_decode(v);
                if !is_recognized_query_key(&key) {
                    return Err(BacktestError::Validation(
                        "Unrecognized query parameter for chart preview.".to_string(),
                    ));
                }
                if !seen_keys.insert(key.clone()) {
                    return Err(BacktestError::Validation(format!(
                        "Duplicate query parameter '{key}'."
                    )));
                }
                match key.as_str() {
                    "d" => {
                        if val.trim().is_empty() {
                            return Err(BacktestError::Validation(
                                "Query parameter 'd' cannot be empty.".to_string(),
                            ));
                        }
                        has_d = true;
                    }
                    "data" => has_data = true,
                    "series" => has_series = true,
                    "scale" => {
                        let s = val.trim();
                        if !s.eq_ignore_ascii_case("linear") && !s.eq_ignore_ascii_case("log") {
                            return Err(BacktestError::Validation(
                                "Query parameter 'scale' must be 'linear' or 'log'.".to_string(),
                            ));
                        }
                    }
                    "start" | "end" => {
                        if !is_iso_date(val.trim()) {
                            return Err(BacktestError::Validation(format!(
                                "Query parameter '{key}' must be YYYY-MM-DD."
                            )));
                        }
                    }
                    _ => {}
                }
            }

            if (has_d && (has_data || has_series)) || (has_data && has_series) {
                return Err(BacktestError::Validation(
                    "Conflicting chart payload parameters.".to_string(),
                ));
            }
        }
        Ok(Self::parse(raw_query))
    }

    /// Produces a deterministic, percent-encoded canonical query string from the validated fields
    /// of this [`ChartQuery`] so semantically equivalent URLs share a single edge cache entry.
    #[must_use]
    pub fn canonical_cache_query(&self) -> String {
        #[derive(serde::Serialize)]
        struct CanonicalBacktest<'a> {
            display_name: &'a str,
            portfolio: &'a Portfolio,
            initial_capital: f64,
            risk_free_rate: RiskFreeRate,
        }
        #[derive(serde::Serialize)]
        struct CanonicalQuery<'a> {
            benchmarks: &'a [String],
            custom: Vec<CanonicalBacktest<'a>>,
            log_scale: bool,
            start: Option<&'a str>,
            end: Option<&'a str>,
            strategy_filter: Option<&'a str>,
            selected_custom: Option<usize>,
        }

        let canonical = CanonicalQuery {
            benchmarks: &self.built_in_benchmarks,
            custom: self
                .custom_backtests
                .iter()
                .map(|bt| CanonicalBacktest {
                    display_name: &bt.display_name,
                    portfolio: &bt.portfolio,
                    initial_capital: bt.initial_capital,
                    risk_free_rate: bt.risk_free_rate,
                })
                .collect(),
            log_scale: self.scale == ChartScale::Log,
            start: self.start_date.as_deref(),
            end: self.end_date.as_deref(),
            strategy_filter: self.strategy_filter.as_deref(),
            selected_custom: self.selected_custom,
        };
        let json = serde_json::to_vec(&canonical).unwrap_or_default();
        let compressed = miniz_oxide::deflate::compress_to_vec(&json, 6);
        format!("k={}", URL_SAFE_NO_PAD.encode(compressed))
    }

    /// Parses a URL query string (with or without leading `?`) into validated chart state.
    ///
    /// Falls back to the default visible benchmarks (`VT`) when `?d=` / `?data=` / `?series=`
    /// is absent or contains no valid tokens.
    #[must_use]
    pub fn parse(raw_query: &str) -> Self {
        let query = raw_query.strip_prefix('?').unwrap_or(raw_query);
        if query.len() > MAX_OG_QUERY_BYTES {
            return Self {
                built_in_benchmarks: default_benchmark_tickers(),
                custom_backtests: Vec::new(),
                scale: ChartScale::Linear,
                start_date: None,
                end_date: None,
                strategy_filter: None,
                selected_custom: None,
            };
        }

        let mut d_val: Option<String> = None;
        let mut data_val: Option<String> = None;
        let mut series_val: Option<String> = None;
        let mut scale_override: Option<ChartScale> = None;
        let mut start_date: Option<String> = None;
        let mut end_date: Option<String> = None;

        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode(k);
            let val = percent_decode(v);
            match key.as_str() {
                "d" => d_val = Some(val),
                "data" => data_val = Some(val),
                "series" => series_val = Some(val),
                "scale" if val.eq_ignore_ascii_case("log") => {
                    scale_override = Some(ChartScale::Log)
                }
                "start" if is_iso_date(val.trim()) => start_date = Some(val.trim().to_string()),
                "end" if is_iso_date(val.trim()) => end_date = Some(val.trim().to_string()),
                _ => {}
            }
        }

        if let Some(compressed_token) = d_val
            && let Some(decoded) = decode_compressed_share(compressed_token.trim())
        {
            return Self {
                scale: scale_override.unwrap_or(decoded.scale),
                start_date: start_date.or(decoded.start_date),
                end_date: end_date.or(decoded.end_date),
                ..decoded
            };
        }

        let scale = scale_override.unwrap_or(ChartScale::Linear);

        let raw_series = data_val.or(series_val);
        let mut built_in_benchmarks = Vec::new();
        let mut custom_backtests = Vec::new();

        if let Some(series_str) = raw_series {
            for raw_token in series_str.split(',') {
                let trimmed = raw_token.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with(CUSTOM_TOKEN_PREFIX) {
                    if custom_backtests.len() < MAX_OG_CUSTOM_PORTFOLIOS
                        && let Some(bt) = decode_custom_token(trimmed)
                    {
                        custom_backtests.push(bt);
                    }
                } else if built_in_benchmarks.len() < MAX_OG_BENCHMARKS
                    && let Ok(norm) = normalize_ticker(trimmed)
                    && norm != "PORTFOLIO"
                    && !built_in_benchmarks.contains(&norm)
                {
                    built_in_benchmarks.push(norm);
                }
            }
        }

        if built_in_benchmarks.is_empty() && custom_backtests.is_empty() {
            built_in_benchmarks = default_benchmark_tickers();
        }

        Self {
            built_in_benchmarks,
            custom_backtests,
            scale,
            start_date,
            end_date,
            strategy_filter: None,
            selected_custom: None,
        }
    }

    /// Collects the deduplicated list of market tickers needed to render this query.
    ///
    /// # Errors
    ///
    /// Returns [`BacktestError::Validation`] if the combined query references more than
    /// `max_tickers`.
    pub fn required_tickers(&self, max_tickers: usize) -> Result<Vec<String>, BacktestError> {
        let mut tickers = Vec::new();
        let mut seen = HashSet::new();

        for bt in &self.custom_backtests {
            for ticker in bt.portfolio.leaf_tickers() {
                if seen.insert(ticker.clone()) {
                    tickers.push(ticker);
                }
            }
        }
        for bench in &self.built_in_benchmarks {
            if seen.insert(bench.clone()) {
                tickers.push(bench.clone());
            }
        }
        if seen.insert(RISK_FREE_RATE_TICKER.to_string()) {
            tickers.push(RISK_FREE_RATE_TICKER.to_string());
        }

        if tickers.len() > max_tickers {
            return Err(BacktestError::Validation(format!(
                "Chart preview may reference at most {max_tickers} unique tickers."
            )));
        }
        Ok(tickers)
    }
}

/// Escapes text for safe insertion into HTML attribute values and text nodes.
#[must_use]
pub fn html_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Builds Open Graph & Twitter Card metadata for a request URL (`origin`, `path`, `raw_query`).
#[must_use]
pub fn build_og_metadata(origin: &str, path: &str, raw_query: &str) -> OgMetadata {
    let parsed = ChartQuery::parse(raw_query);
    let clean_query = raw_query.strip_prefix('?').unwrap_or(raw_query);
    // Drop oversized query strings so arbitrary URL bloat is never reflected into `<meta>` tags.
    let page_query_suffix = if clean_query.is_empty() || clean_query.len() > MAX_OG_QUERY_BYTES {
        String::new()
    } else {
        format!("?{clean_query}")
    };
    let image_query_suffix = canonicalize_og_query(raw_query);

    let mut names: Vec<String> = parsed
        .custom_backtests
        .iter()
        .map(|bt| bt.display_name.clone())
        .collect();
    for bench in &parsed.built_in_benchmarks {
        names.push(benchmark_label(bench).to_string());
    }

    let (title, description) = if parsed.custom_backtests.is_empty() {
        (
            "Portfolio Backtester — Allocation & Rebalance Analytics".to_string(),
            "Compare portfolio allocations, rebalancing rules, trend following, and DCA with real daily market data.".to_string(),
        )
    } else {
        let joined = names.join(" vs ");
        let short_title = if joined.chars().count() > 90 {
            let truncated: String = joined.chars().take(87).collect();
            format!("{truncated}...")
        } else {
            joined.clone()
        };
        (
            format!("{short_title} — Portfolio Backtester"),
            format!(
                "Interactive growth curve, Sharpe ratio, CAGR, and drawdown comparison: {joined}."
            ),
        )
    };

    let clean_origin = origin.trim_end_matches('/');
    OgMetadata {
        title,
        description,
        image_url: format!("{clean_origin}/api/og-chart.png{image_query_suffix}"),
        page_url: format!("{clean_origin}{path}{page_query_suffix}"),
        width: crate::og_chart::OG_WIDTH,
        height: crate::og_chart::OG_HEIGHT,
    }
}

/// Injects Open Graph and Twitter Card `<meta>` tags before `</head>` in an HTML document.
#[must_use]
pub fn inject_og_meta_tags(html: &str, og: &OgMetadata) -> String {
    let title = html_escape(&og.title);
    let description = html_escape(&og.description);
    let image_url = html_escape(&og.image_url);
    let page_url = html_escape(&og.page_url);

    let meta_block = format!(
        r#"    <meta property="og:type" content="website" />
    <meta property="og:site_name" content="Portfolio Backtester" />
    <meta property="og:title" content="{title}" />
    <meta property="og:description" content="{description}" />
    <meta property="og:url" content="{page_url}" />
    <meta property="og:image" content="{image_url}" />
    <meta property="og:image:type" content="image/png" />
    <meta property="og:image:width" content="{width}" />
    <meta property="og:image:height" content="{height}" />
    <meta name="twitter:card" content="summary_large_image" />
    <meta name="twitter:title" content="{title}" />
    <meta name="twitter:description" content="{description}" />
    <meta name="twitter:image" content="{image_url}" />
"#,
        width = og.width,
        height = og.height,
    );

    if let Some(pos) = html.find("</head>") {
        let mut out = String::with_capacity(html.len() + meta_block.len());
        out.push_str(&html[..pos]);
        out.push_str(&meta_block);
        out.push_str(&html[pos..]);
        out
    } else {
        format!("{meta_block}{html}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_token(json: &str) -> String {
        format!("c:{}", URL_SAFE_NO_PAD.encode(json.as_bytes()))
    }

    #[test]
    fn decodes_backtest_tokens_with_native_and_overlay_strategies() {
        let kai_json = r#"{"n":"Kai Wealth","a":[["JAAA",40],["GLDM",60]],"r":3,"f":4.36,"p":{"name":"Kai Wealth","slices":[{"kind":"ticker","symbol":"JAAA","weight":40},{"kind":"ticker","symbol":"GLDM","weight":60}]},"o":[{"kind":"drift_band_rebalance","name":"Drift ±3%","threshold_pct":3}]}"#;
        let trend_json = r#"{"n":"Trend Following","a":[["SPY",60],["GLD",40]],"r":null,"f":4.36,"p":{"name":"Trend Following","slices":[{"kind":"ticker","symbol":"SPY","weight":60},{"kind":"ticker","symbol":"GLD","weight":40}],"strategies":[{"kind":"risk_parity","name":"Risk Parity 63d","vol_lookback_days":63,"check_frequency":"weekly"}]},"o":[]}"#;

        let q = format!(
            "?data=SPY,{},{}&scale=log&start=2022-01-01",
            encode_token(kai_json),
            encode_token(trend_json)
        );
        let parsed = ChartQuery::parse(&q);

        assert_eq!(parsed.built_in_benchmarks, vec!["SPY"]);
        assert_eq!(parsed.scale, ChartScale::Log);
        assert_eq!(parsed.start_date.as_deref(), Some("2022-01-01"));
        assert_eq!(parsed.custom_backtests.len(), 2);

        // Kai Wealth shows overlay tag; Trend Following omits native Risk Parity from its display name
        assert_eq!(
            parsed.custom_backtests[0].display_name,
            "Kai Wealth ±3% rebalance"
        );
        assert_eq!(parsed.custom_backtests[0].portfolio.strategies.len(), 1);
        assert_eq!(parsed.custom_backtests[1].display_name, "Trend Following");
        assert_eq!(parsed.custom_backtests[1].portfolio.strategies.len(), 1);
    }

    #[test]
    fn escapes_html_in_injected_og_meta_tags() {
        let malicious_json =
            r#"{"n":"Test \"<script>alert(1)</script>\"","a":[["SPY",100]],"r":null}"#;
        let query = format!("?data={}", encode_token(malicious_json));
        let og = build_og_metadata(
            "https://app.portfolio-backtester.workers.dev",
            "/backtest",
            &query,
        );
        let html = "<!doctype html><html><head><title>App</title></head><body></body></html>";
        let rendered = inject_og_meta_tags(html, &og);

        assert!(rendered.contains(r#"property="og:image""#));
        assert!(rendered.contains(r#"name="twitter:card" content="summary_large_image""#));
        assert!(rendered.contains("/api/og-chart.png?data="));
        assert!(!rendered.contains("<script>"));
        assert!(rendered.contains("&lt;script&gt;"));
    }

    #[test]
    fn defaults_to_standard_benchmarks_when_query_is_empty() {
        let parsed = ChartQuery::parse("");
        assert_eq!(parsed.built_in_benchmarks, vec!["VT"]);
        assert!(parsed.custom_backtests.is_empty());
    }

    #[test]
    fn omits_oversized_query_string_from_og_metadata_urls() {
        let oversized = format!("?data={}", "A".repeat(MAX_OG_QUERY_BYTES + 128));
        let og = build_og_metadata(
            "https://app.portfolio-backtester.workers.dev",
            "/backtest",
            &oversized,
        );
        assert_eq!(
            og.image_url,
            "https://app.portfolio-backtester.workers.dev/api/og-chart.png"
        );
        assert_eq!(
            og.page_url,
            "https://app.portfolio-backtester.workers.dev/backtest"
        );
    }

    #[test]
    fn decodes_compressed_d_param_with_flat_native_and_overlay_strategies() {
        let json = r#"{"v":1,"b":["SPY"],"c":[{"n":"Kai Wealth","a":[["JAAA",40],["GLDM",60]],"r":3,"o":[{"kind":"drift_band_rebalance","name":"Rebalance Drift ±3%","threshold_pct":3}]},{"n":"Basic Trend Following","a":[["VT",60],["USFR",15],["GLDM",15],["IBIT",10]],"ns":[{"kind":"risk_parity","name":"Risk Parity 63d","vol_lookback_days":63,"check_frequency":"weekly"}]}],"l":true,"s":"2022-01-01"}"#;
        let deflated = miniz_oxide::deflate::compress_to_vec(json.as_bytes(), 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);
        // Pure alphanumeric/URL-safe characters with zero percent-encoding
        assert!(
            encoded
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );

        let parsed = ChartQuery::parse(&format!("?d={encoded}"));
        assert_eq!(parsed.built_in_benchmarks, vec!["SPY"]);
        assert_eq!(parsed.scale, ChartScale::Log);
        assert_eq!(parsed.start_date.as_deref(), Some("2022-01-01"));
        assert_eq!(parsed.custom_backtests.len(), 2);
        assert_eq!(
            parsed.custom_backtests[0].display_name,
            "Kai Wealth ±3% rebalance"
        );
        assert_eq!(
            parsed.custom_backtests[0].risk_free_rate,
            RiskFreeRate::Historical
        );
        assert_eq!(parsed.custom_backtests[0].portfolio.strategies.len(), 1);
        assert_eq!(
            parsed.custom_backtests[1].display_name,
            "Basic Trend Following"
        );
        assert_eq!(parsed.custom_backtests[1].portfolio.strategies.len(), 1);
    }

    #[test]
    fn decodes_explicit_fixed_risk_free_rate_from_f_field() {
        let json = r#"{"v":1,"b":["VT"],"c":[{"n":"Fixed RF","a":[["SPY",100]],"f":3.5}]}"#;
        let deflated = miniz_oxide::deflate::compress_to_vec(json.as_bytes(), 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);

        let parsed = ChartQuery::parse(&format!("?d={encoded}"));
        assert_eq!(parsed.custom_backtests.len(), 1);
        assert_eq!(
            parsed.custom_backtests[0].risk_free_rate,
            RiskFreeRate::Fixed { rate_pct: 3.5 }
        );
    }

    #[test]
    fn rejects_decompression_bomb_in_compressed_d_param() {
        // Compress a 64 KiB repetitive payload (> MAX_DECOMPRESSED_SHARE_BYTES) into a tiny deflate stream
        let bomb = vec![b'A'; MAX_DECOMPRESSED_SHARE_BYTES + 16_384];
        let deflated = miniz_oxide::deflate::compress_to_vec(&bomb, 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);
        assert!(encoded.len() < 512, "deflated bomb should be small");

        let parsed = ChartQuery::parse(&format!("?d={encoded}"));
        // Safely falls back to default benchmarks without exhausting memory
        assert_eq!(parsed.built_in_benchmarks, vec!["VT"]);
        assert!(parsed.custom_backtests.is_empty());
    }

    #[test]
    fn required_tickers_deduplicates_and_enforces_limit() {
        let json = r#"{"v":1,"b":["SPY","VT"],"c":[{"n":"Mix","a":[["SPY",60],["GLDM",40]]}]}"#;
        let deflated = miniz_oxide::deflate::compress_to_vec(json.as_bytes(), 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);
        let query = ChartQuery::parse(&format!("?d={encoded}"));

        let tickers = query.required_tickers(10).expect("within ticker limit");
        assert_eq!(tickers, vec!["GLDM", "SPY", "VT", RISK_FREE_RATE_TICKER]);

        let err = query
            .required_tickers(3)
            .expect_err("should reject queries exceeding max_tickers");
        assert!(matches!(err, BacktestError::Validation(_)));
    }

    #[test]
    fn custom_backtest_builds_full_history_request_without_mutation() {
        let json = r#"{"v":1,"b":["VT"],"c":[{"n":"Fixed","a":[["SPY",100]],"c":25000,"f":3.5,"w":true,"s":"2022-01-01","e":"2023-12-31"}]}"#;
        let deflated = miniz_oxide::deflate::compress_to_vec(json.as_bytes(), 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);
        let query = ChartQuery::parse(&format!("?d={encoded}"));
        let bt = &query.custom_backtests[0];

        let req = bt.to_full_history_request();
        assert_eq!(req.initial_capital, 25_000.0);
        assert_eq!(req.risk_free_rate, RiskFreeRate::Fixed { rate_pct: 3.5 });
        assert!(!req.align_to_benchmarks);
        assert!(!req.include_benchmarks);
        assert!(req.start_date.is_none());
        assert!(req.end_date.is_none());
        assert_eq!(req.portfolio.slices.len(), 1);
    }

    #[test]
    fn parse_strict_rejects_unknown_cache_busting_query_params() {
        let ok = ChartQuery::parse_strict("?series=VT&scale=log").expect("recognized keys valid");
        assert_eq!(ok.built_in_benchmarks, vec!["VT"]);
        assert_eq!(ok.scale, ChartScale::Log);

        // Equivalent queries in different parameter order / casing yield identical canonical keys.
        let ok_reordered =
            ChartQuery::parse_strict("?scale=LOG&data=vt").expect("equivalent query valid");
        assert_eq!(
            ok.canonical_cache_query(),
            ok_reordered.canonical_cache_query()
        );

        for invalid in [
            "?series=VT&cb=12345",
            "?series=VT&ticks=nonce",
            "?series=VT&scale=nonce",
            "?series=VT&start=not-a-date",
            "?series=VT&&scale=log",
            "?series=VT&series=SPY",
            "?d=abc&data=VT",
        ] {
            let err = ChartQuery::parse_strict(invalid)
                .expect_err(&format!("must reject cache-busting query: {invalid}"));
            assert!(matches!(err, BacktestError::Validation(_)));
        }
    }

    #[test]
    fn build_og_metadata_strips_unrecognized_tracking_params_from_image_url() {
        let og = build_og_metadata(
            "https://example.com",
            "/backtest",
            "series=VT&fbclid=abc123&scale=log",
        );
        assert_eq!(
            og.image_url,
            "https://example.com/api/og-chart.png?series=VT&scale=log"
        );
    }

    #[test]
    fn accepts_arbitrary_valid_benchmark_ticker_in_compressed_share_links() {
        let envelope = r#"{"v":1,"b":["VTI"],"c":[]}"#;
        let deflated = miniz_oxide::deflate::compress_to_vec(envelope.as_bytes(), 9);
        let encoded = URL_SAFE_NO_PAD.encode(&deflated);

        let parsed = ChartQuery::parse(&format!("?d={encoded}"));
        assert_eq!(parsed.built_in_benchmarks, vec!["VTI"]);
    }

    fn d_param(json: &str) -> String {
        let deflated = miniz_oxide::deflate::compress_to_vec(json.as_bytes(), 9);
        URL_SAFE_NO_PAD.encode(&deflated)
    }

    const TWO_BACKTESTS: &str = r#""c":[{"n":"A","a":[["SPY",100]]},{"n":"B","a":[["QQQ",100]]}]"#;

    #[test]
    fn decodes_strategy_filter_and_selected_backtest_from_d_param() {
        let json = format!(r#"{{"v":1,{TWO_BACKTESTS},"sel":1,"sf":"Trend 21/126d Weekly"}}"#);

        let parsed = ChartQuery::parse(&format!("?d={}", d_param(&json)));

        assert_eq!(
            parsed.strategy_filter.as_deref(),
            Some("Trend 21/126d Weekly")
        );
        assert_eq!(parsed.selected_custom, Some(1));
    }

    #[test]
    fn strategy_filter_is_sanitized_and_blank_filters_are_dropped() {
        let long = "x".repeat(300);
        let json = format!(r#"{{"v":1,{TWO_BACKTESTS},"sf":"  Trend\u0007 A  "}}"#);
        let parsed = ChartQuery::parse(&format!("?d={}", d_param(&json)));
        assert_eq!(parsed.strategy_filter.as_deref(), Some("Trend A"));

        let json = format!(r#"{{"v":1,{TWO_BACKTESTS},"sf":"{long}"}}"#);
        let parsed = ChartQuery::parse(&format!("?d={}", d_param(&json)));
        assert_eq!(parsed.strategy_filter.map(|f| f.chars().count()), Some(120));

        let json = format!(r#"{{"v":1,{TWO_BACKTESTS},"sf":"   "}}"#);
        assert_eq!(
            ChartQuery::parse(&format!("?d={}", d_param(&json))).strategy_filter,
            None
        );
    }

    #[test]
    fn selection_that_is_a_benchmark_or_out_of_range_selects_no_custom_backtest() {
        for sel in [r#""SPY""#, "7", "-1"] {
            let json = format!(r#"{{"v":1,"b":["SPY"],{TWO_BACKTESTS},"sel":{sel}}}"#);
            let parsed = ChartQuery::parse(&format!("?d={}", d_param(&json)));
            assert_eq!(parsed.selected_custom, None, "sel={sel}");
        }
    }

    #[test]
    fn strategy_filter_changes_the_canonical_cache_key_so_previews_do_not_collide() {
        let base = format!(r#"{{"v":1,{TWO_BACKTESTS}}}"#);
        let filtered = format!(r#"{{"v":1,{TWO_BACKTESTS},"sf":"Trend"}}"#);
        let other_selection = format!(r#"{{"v":1,{TWO_BACKTESTS},"sf":"Trend","sel":1}}"#);

        let key = |json: &str| {
            ChartQuery::parse(&format!("?d={}", d_param(json))).canonical_cache_query()
        };

        assert_ne!(key(&base), key(&filtered));
        assert_ne!(key(&filtered), key(&other_selection));
    }
}
