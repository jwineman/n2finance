//! Pure, I/O-free on-chain crypto asset identifiers, URL/alias parsing, and GeckoTerminal +
//! DefiLlama daily price parsers.
//!
//! Supported on-chain identifiers use the canonical form `{network}:{address}` (for example
//! `base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3` or
//! `solana:So11111111111111111111111111111111111111112`). Users may also paste DexScreener or
//! GeckoTerminal token/pool URLs, which normalize to the same canonical identifier.

use crate::error::ParseError;
use crate::models::{DailyBar, PriceSeries};
use crate::yahoo_parse::sanitize_metadata;
use chrono::DateTime;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;

/// Allowlisted blockchain networks supported by our on-chain price adapters.
///
/// Using a closed enum makes unsupported network slugs and URL path injection unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnChainNetwork {
    Base,
    Ethereum,
    Solana,
    Arbitrum,
    Polygon,
    Bsc,
    Robinhood,
}

impl OnChainNetwork {
    /// Parses a canonical network slug or common alias (case-insensitive).
    #[must_use]
    pub fn parse_alias(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "base" => Some(Self::Base),
            "eth" | "ethereum" => Some(Self::Ethereum),
            "solana" | "sol" => Some(Self::Solana),
            "arbitrum" | "arb" => Some(Self::Arbitrum),
            "polygon" | "poly" | "polygon_pos" | "matic" => Some(Self::Polygon),
            "bsc" | "bnb" => Some(Self::Bsc),
            "robinhood" | "rh" => Some(Self::Robinhood),
            _ => None,
        }
    }

    /// Canonical user-facing & storage prefix (e.g. `base`, `eth`, `solana`, `robinhood`).
    #[must_use]
    pub const fn canonical_slug(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Ethereum => "eth",
            Self::Solana => "solana",
            Self::Arbitrum => "arbitrum",
            Self::Polygon => "polygon",
            Self::Bsc => "bsc",
            Self::Robinhood => "robinhood",
        }
    }

    /// Network slug expected by GeckoTerminal v2 API routes.
    #[must_use]
    pub const fn geckoterminal_id(self) -> &'static str {
        match self {
            Self::Polygon => "polygon_pos",
            _ => self.canonical_slug(),
        }
    }

    /// Human-readable chain display label.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Ethereum => "Ethereum",
            Self::Solana => "Solana",
            Self::Arbitrum => "Arbitrum",
            Self::Polygon => "Polygon",
            Self::Bsc => "BNB Chain",
            Self::Robinhood => "Robinhood",
        }
    }

    /// Returns `true` for EVM networks (hex `0x...` addresses, case-insensitive) and `false` for
    /// Solana (case-sensitive Base58 addresses).
    #[must_use]
    pub const fn is_evm(self) -> bool {
        !matches!(self, Self::Solana)
    }
}

/// Validated, immutable on-chain token or pool identifier (`{network}:{address}`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OnChainAsset {
    pub network: OnChainNetwork,
    pub address: String,
}

impl fmt::Display for OnChainAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.network.canonical_slug(), self.address)
    }
}

impl OnChainAsset {
    /// Canonical storage/API identifier string (e.g. `base:0x7afe...`).
    #[must_use]
    pub fn canonical_id(&self) -> String {
        self.to_string()
    }
}

/// Validates and normalizes an on-chain address for `network`.
///
/// - EVM chains accept standard 20-byte addresses (`0x` + 40 hex chars) and 32-byte Uniswap v4
///   pool IDs (`0x` + 64 hex chars), normalized to lowercase.
/// - Solana accepts 32..=44 Base58 characters (`[1-9A-HJ-NP-Za-km-z]`), preserving exact case.
#[must_use]
pub fn normalize_chain_address(network: OnChainNetwork, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if network.is_evm() {
        let hex_part = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))?;
        if (hex_part.len() == 40 || hex_part.len() == 64)
            && hex_part.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(format!("0x{}", hex_part.to_ascii_lowercase()));
        }
        None
    } else if (32..=44).contains(&trimmed.len()) && trimmed.bytes().all(is_base58_byte) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn is_base58_byte(b: u8) -> bool {
    matches!(b, b'1'..=b'9' | b'A'..=b'H' | b'J'..=b'N' | b'P'..=b'Z' | b'a'..=b'k' | b'm'..=b'z')
}

/// Parses an explicit `chain:address` string or a pasted DexScreener / GeckoTerminal URL.
///
/// Returns `None` when `raw` does not look like an on-chain identifier or URL (allowing callers
/// to fall through to traditional Yahoo ticker parsing). Returns `Some(Err(...))` when the input
/// uses on-chain syntax or a supported explorer URL but fails chain/address validation.
pub fn parse_onchain_input(raw: &str) -> Option<Result<OnChainAsset, ParseError>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(parsed_url) = parse_explorer_url(trimmed) {
        return Some(parsed_url);
    }

    let (raw_chain, raw_addr) = trimmed.split_once(':')?;
    let Some(network) = OnChainNetwork::parse_alias(raw_chain) else {
        return Some(Err(ParseError::InvalidTicker {
            input: preview_input(trimmed),
        }));
    };
    let Some(address) = normalize_chain_address(network, raw_addr) else {
        return Some(Err(ParseError::InvalidTicker {
            input: preview_input(trimmed),
        }));
    };
    Some(Ok(OnChainAsset { network, address }))
}

/// Fast-path parser for an already-normalized `{network}:{address}` symbol.
#[must_use]
pub fn parse_canonical_onchain(symbol: &str) -> Option<OnChainAsset> {
    let (raw_chain, raw_addr) = symbol.split_once(':')?;
    let network = OnChainNetwork::parse_alias(raw_chain)?;
    let address = normalize_chain_address(network, raw_addr)?;
    Some(OnChainAsset { network, address })
}

fn parse_explorer_url(trimmed: &str) -> Option<Result<OnChainAsset, ParseError>> {
    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &trimmed[8..]
    } else if lower.starts_with("http://") {
        &trimmed[7..]
    } else {
        return None;
    };

    let without_query = rest.split(['?', '#']).next().unwrap_or(rest);
    let mut segments = without_query.split('/').filter(|seg| !seg.is_empty());
    let host = segments.next()?.to_ascii_lowercase();

    let (raw_chain, raw_addr) = match host.as_str() {
        "dexscreener.com" | "www.dexscreener.com" => {
            let chain = segments.next();
            let addr = segments.next();
            match (chain, addr) {
                (Some(c), Some(a)) => (c, a),
                _ => {
                    return Some(Err(ParseError::InvalidTicker {
                        input: preview_input(trimmed),
                    }));
                }
            }
        }
        "geckoterminal.com" | "www.geckoterminal.com" => {
            let chain = segments.next();
            let kind = segments.next();
            let addr = segments.next();
            match (chain, kind, addr) {
                (Some(c), Some(k), Some(a))
                    if k.eq_ignore_ascii_case("pools") || k.eq_ignore_ascii_case("tokens") =>
                {
                    (c, a)
                }
                _ => {
                    return Some(Err(ParseError::InvalidTicker {
                        input: preview_input(trimmed),
                    }));
                }
            }
        }
        _ => {
            return Some(Err(ParseError::InvalidTicker {
                input: preview_input(trimmed),
            }));
        }
    };

    let Some(network) = OnChainNetwork::parse_alias(raw_chain) else {
        return Some(Err(ParseError::InvalidTicker {
            input: preview_input(trimmed),
        }));
    };
    let Some(address) = normalize_chain_address(network, raw_addr) else {
        return Some(Err(ParseError::InvalidTicker {
            input: preview_input(trimmed),
        }));
    };
    Some(Ok(OnChainAsset { network, address }))
}

fn preview_input(raw: &str) -> String {
    const MAX_BYTES: usize = 48;
    if raw.len() <= MAX_BYTES {
        return raw.to_string();
    }
    let mut end = MAX_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_string()
}

/// Validates a CoinGecko coin ID returned by upstream metadata before interpolating it into a
/// DefiLlama request URL or local cache filename.
///
/// Capped at 64 ASCII bytes so even dot-heavy IDs stay safely below POSIX `NAME_MAX` (255 bytes)
/// after percent-encoding in [`crate`] / `FileDataStore` temp filenames.
#[must_use]
pub fn is_valid_coingecko_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 64
        && raw != "."
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// Which side of a DEX pool corresponds to the requested token (`token=base` vs `token=quote`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolTokenSide {
    Base,
    Quote,
}

impl PoolTokenSide {
    #[must_use]
    pub const fn as_query_param(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Quote => "quote",
        }
    }
}

/// Resolved GeckoTerminal pool target ready for `/ohlcv/day` fetching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeckoPoolTarget {
    pub pool_address: String,
    pub token_side: PoolTokenSide,
}

/// Token metadata extracted from GeckoTerminal's OHLCV response `meta` block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeckoTokenMeta {
    pub symbol: Option<String>,
    pub name: Option<String>,
    pub coingecko_coin_id: Option<String>,
}

/// Parsed single page of GeckoTerminal daily OHLCV candles.
#[derive(Debug, Clone)]
pub struct GeckoOhlcvPage {
    pub bars: Vec<DailyBar>,
    pub earliest_timestamp: Option<i64>,
    pub raw_candle_count: usize,
    pub token_meta: GeckoTokenMeta,
}

#[derive(Debug, Deserialize)]
struct GeckoTokenPoolsResponse {
    #[serde(default)]
    data: Vec<GeckoPoolRecord>,
}

#[derive(Debug, Deserialize)]
struct GeckoSinglePoolResponse {
    data: Option<GeckoPoolRecord>,
}

#[derive(Debug, Deserialize)]
struct GeckoPoolRecord {
    attributes: Option<GeckoPoolAttributes>,
    relationships: Option<GeckoPoolRelationships>,
}

#[derive(Debug, Deserialize)]
struct GeckoPoolAttributes {
    address: Option<String>,
    volume_usd: Option<GeckoPoolVolume>,
}

#[derive(Debug, Deserialize)]
struct GeckoPoolVolume {
    h24: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GeckoPoolRelationships {
    base_token: Option<GeckoRelationshipRef>,
    quote_token: Option<GeckoRelationshipRef>,
}

#[derive(Debug, Deserialize)]
struct GeckoRelationshipRef {
    data: Option<GeckoRelationshipData>,
}

#[derive(Debug, Deserialize)]
struct GeckoRelationshipData {
    id: Option<String>,
}

fn relationship_matches_asset(rel: &Option<GeckoRelationshipRef>, asset: &OnChainAsset) -> bool {
    let Some(id) = rel
        .as_ref()
        .and_then(|r| r.data.as_ref())
        .and_then(|d| d.id.as_deref())
    else {
        return false;
    };
    let expected_prefix = format!("{}_", asset.network.geckoterminal_id());
    let Some(addr_part) = id.strip_prefix(&expected_prefix) else {
        return false;
    };
    if asset.network.is_evm() {
        addr_part.eq_ignore_ascii_case(&asset.address)
    } else {
        addr_part == asset.address
    }
}

/// Selects the primary pool from a GeckoTerminal `/tokens/{address}/pools` payload.
///
/// GeckoTerminal returns pools pre-sorted by real market relevance (anti-spam liquidity + volume).
/// We preserve that ordering while preferring pools with positive 24h volume (and where the
/// requested token is the base asset) so spoofed-reserve, zero-volume spam pools cannot hijack
/// price discovery.
///
/// # Errors
/// Returns [`ParseError::InvalidJson`] if the payload is not valid JSON.
pub fn parse_geckoterminal_token_pools(
    symbol: &str,
    asset: &OnChainAsset,
    body: &str,
) -> Result<Option<GeckoPoolTarget>, ParseError> {
    let payload: GeckoTokenPoolsResponse =
        serde_json::from_str(body).map_err(|source| ParseError::InvalidJson {
            symbol: symbol.to_string(),
            source,
        })?;

    let candidates: Vec<(bool, GeckoPoolTarget)> = payload
        .data
        .into_iter()
        .filter_map(|pool| {
            let attrs = pool.attributes?;
            let raw_addr = attrs.address?;
            let pool_address = normalize_chain_address(asset.network, &raw_addr)?;
            let has_volume = attrs
                .volume_usd
                .and_then(|v| v.h24)
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|v| v.is_finite() && v > 0.0);
            let rels = pool.relationships.as_ref();
            let token_side = if rels
                .is_some_and(|r| relationship_matches_asset(&r.quote_token, asset))
                && !rels.is_some_and(|r| relationship_matches_asset(&r.base_token, asset))
            {
                PoolTokenSide::Quote
            } else {
                PoolTokenSide::Base
            };
            Some((
                has_volume,
                GeckoPoolTarget {
                    pool_address,
                    token_side,
                },
            ))
        })
        .collect();

    let best = candidates
        .iter()
        .find(|(has_vol, t)| *has_vol && t.token_side == PoolTokenSide::Base)
        .or_else(|| candidates.iter().find(|(has_vol, _)| *has_vol))
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, t)| t.token_side == PoolTokenSide::Base)
        })
        .or_else(|| candidates.first())
        .map(|(_, target)| target.clone());

    Ok(best)
}

/// Parses a GeckoTerminal single-pool `/pools/{pool_address}` payload (used when the caller pasted
/// a DEX pool address directly, such as from a DexScreener URL).
///
/// # Errors
/// Returns [`ParseError::InvalidJson`] if the payload is not valid JSON.
pub fn parse_geckoterminal_single_pool(
    symbol: &str,
    asset: &OnChainAsset,
    body: &str,
) -> Result<Option<GeckoPoolTarget>, ParseError> {
    let payload: GeckoSinglePoolResponse =
        serde_json::from_str(body).map_err(|source| ParseError::InvalidJson {
            symbol: symbol.to_string(),
            source,
        })?;

    let target = payload.data.and_then(|pool| {
        let raw_addr = pool.attributes?.address?;
        let pool_address = normalize_chain_address(asset.network, &raw_addr)?;
        Some(GeckoPoolTarget {
            pool_address,
            token_side: PoolTokenSide::Base,
        })
    });

    Ok(target)
}

#[derive(Debug, Deserialize)]
struct GeckoOhlcvResponse {
    data: Option<GeckoOhlcvData>,
    meta: Option<GeckoOhlcvMeta>,
}

#[derive(Debug, Deserialize)]
struct GeckoOhlcvData {
    attributes: Option<GeckoOhlcvAttributes>,
}

#[derive(Debug, Deserialize)]
struct GeckoOhlcvAttributes {
    #[serde(default)]
    ohlcv_list: Vec<(i64, f64, f64, f64, f64, f64)>,
}

#[derive(Debug, Deserialize)]
struct GeckoOhlcvMeta {
    base: Option<GeckoMetaToken>,
    quote: Option<GeckoMetaToken>,
}

#[derive(Debug, Deserialize)]
struct GeckoMetaToken {
    name: Option<String>,
    symbol: Option<String>,
    coingecko_coin_id: Option<String>,
    address: Option<String>,
}

/// Parses a GeckoTerminal `/pools/{pool_address}/ohlcv/day` JSON response into UTC daily bars.
///
/// GeckoTerminal always places the token requested via `token=base|quote` in `meta.base` (and
/// includes each side's `address`), so we match by `asset.address` first and fall back to
/// `meta.base`.
///
/// # Errors
/// Returns [`ParseError::InvalidJson`] if the payload is not valid JSON.
pub fn parse_geckoterminal_ohlcv(
    symbol: &str,
    asset: &OnChainAsset,
    body: &str,
) -> Result<GeckoOhlcvPage, ParseError> {
    let payload: GeckoOhlcvResponse =
        serde_json::from_str(body).map_err(|source| ParseError::InvalidJson {
            symbol: symbol.to_string(),
            source,
        })?;

    let raw_candles = payload
        .data
        .and_then(|d| d.attributes)
        .map(|a| a.ohlcv_list)
        .unwrap_or_default();

    let raw_candle_count = raw_candles.len();
    let mut earliest_timestamp: Option<i64> = None;
    let mut by_date: BTreeMap<String, (i64, DailyBar)> = BTreeMap::new();

    for (ts, _open, _high, _low, close, _volume) in raw_candles {
        earliest_timestamp = Some(match earliest_timestamp {
            Some(prev) => prev.min(ts),
            None => ts,
        });
        if !close.is_finite() || close <= 0.0 {
            continue;
        }
        let Some(dt) = DateTime::from_timestamp(ts, 0) else {
            continue;
        };
        let date_str = dt.format("%Y-%m-%d").to_string();
        let should_replace = by_date
            .get(&date_str)
            .is_none_or(|(prev_ts, _)| ts >= *prev_ts);
        if should_replace {
            by_date.insert(
                date_str.clone(),
                (
                    ts,
                    DailyBar {
                        date: date_str,
                        close,
                        adj_close: close,
                    },
                ),
            );
        }
    }

    let addr_matches = |meta: &GeckoMetaToken| -> bool {
        meta.address.as_deref().is_some_and(|a| {
            if asset.network.is_evm() {
                a.eq_ignore_ascii_case(&asset.address)
            } else {
                a == asset.address
            }
        })
    };

    let chosen_meta = payload.meta.and_then(|m| {
        if m.quote.as_ref().is_some_and(addr_matches) && !m.base.as_ref().is_some_and(addr_matches)
        {
            m.quote
        } else {
            m.base.or(m.quote)
        }
    });

    let token_meta = match chosen_meta {
        Some(m) => GeckoTokenMeta {
            symbol: m
                .symbol
                .map(|s| sanitize_metadata(&s, 32))
                .filter(|s| !s.is_empty()),
            name: m
                .name
                .map(|s| sanitize_metadata(&s, 96))
                .filter(|s| !s.is_empty()),
            coingecko_coin_id: m
                .coingecko_coin_id
                .map(|s| s.trim().to_string())
                .filter(|s| is_valid_coingecko_id(s)),
        },
        None => GeckoTokenMeta::default(),
    };

    Ok(GeckoOhlcvPage {
        bars: by_date.into_values().map(|(_, bar)| bar).collect(),
        earliest_timestamp,
        raw_candle_count,
        token_meta,
    })
}

#[derive(Debug, Deserialize)]
struct DefiLlamaChartResponse {
    #[serde(default)]
    coins: BTreeMap<String, DefiLlamaCoinChart>,
}

#[derive(Debug, Deserialize)]
struct DefiLlamaCoinChart {
    #[serde(default)]
    prices: Vec<DefiLlamaPricePoint>,
}

#[derive(Debug, Deserialize)]
struct DefiLlamaPricePoint {
    timestamp: i64,
    price: f64,
}

/// Parsed single page of DefiLlama `coins.llama.fi/chart` daily prices.
#[derive(Debug, Clone)]
pub struct DefiLlamaChartPage {
    pub bars: Vec<DailyBar>,
    pub earliest_timestamp: Option<i64>,
}

/// Parses a DefiLlama `coins.llama.fi/chart/coingecko:{id}` JSON response into UTC daily bars.
///
/// # Errors
/// Returns [`ParseError::InvalidJson`] if the payload is not valid JSON.
pub fn parse_defillama_chart(
    symbol: &str,
    coingecko_id: &str,
    body: &str,
) -> Result<DefiLlamaChartPage, ParseError> {
    let payload: DefiLlamaChartResponse =
        serde_json::from_str(body).map_err(|source| ParseError::InvalidJson {
            symbol: symbol.to_string(),
            source,
        })?;

    let key = format!("coingecko:{coingecko_id}");
    let Some(coin) = payload.coins.get(&key) else {
        return Ok(DefiLlamaChartPage {
            bars: Vec::new(),
            earliest_timestamp: None,
        });
    };

    let mut earliest_timestamp: Option<i64> = None;
    let mut by_date: BTreeMap<String, (i64, DailyBar)> = BTreeMap::new();
    for pt in &coin.prices {
        earliest_timestamp = Some(match earliest_timestamp {
            Some(prev) => prev.min(pt.timestamp),
            None => pt.timestamp,
        });
        if !pt.price.is_finite() || pt.price <= 0.0 {
            continue;
        }
        let Some(dt) = DateTime::from_timestamp(pt.timestamp, 0) else {
            continue;
        };
        let date_str = dt.format("%Y-%m-%d").to_string();
        let should_replace = by_date
            .get(&date_str)
            .is_none_or(|(prev_ts, _)| pt.timestamp >= *prev_ts);
        if should_replace {
            by_date.insert(
                date_str.clone(),
                (
                    pt.timestamp,
                    DailyBar {
                        date: date_str,
                        close: pt.price,
                        adj_close: pt.price,
                    },
                ),
            );
        }
    }

    Ok(DefiLlamaChartPage {
        bars: by_date.into_values().map(|(_, bar)| bar).collect(),
        earliest_timestamp,
    })
}

/// Combines primary GeckoTerminal pool bars with optional DefiLlama pre-pool backfill bars.
///
/// Primary bars always win on overlapping dates; backfill bars are only prepended strictly prior
/// to the earliest primary bar (or used directly if `primary` is empty).
#[must_use]
pub fn merge_onchain_bars(primary: Vec<DailyBar>, backfill: Vec<DailyBar>) -> Vec<DailyBar> {
    let mut by_date: BTreeMap<String, DailyBar> = BTreeMap::new();
    for bar in primary {
        by_date.insert(bar.date.clone(), bar);
    }

    let earliest_primary_date = by_date.keys().next().cloned();
    for bar in backfill {
        let should_include = match &earliest_primary_date {
            Some(first_primary) => bar.date < *first_primary,
            None => true,
        };
        if should_include {
            by_date.entry(bar.date.clone()).or_insert(bar);
        }
    }

    by_date.into_values().collect()
}

/// Formats a compact, sanitized display name stored in `PriceSeries.name` (e.g. `"BLOCKTRONICS (Base)"`).
#[must_use]
pub fn format_onchain_display_name(
    network: OnChainNetwork,
    meta: &GeckoTokenMeta,
) -> Option<String> {
    let label = meta
        .symbol
        .as_deref()
        .or(meta.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let formatted = format!("{label} ({})", network.display_name());
    Some(sanitize_metadata(&formatted, 120))
}

/// Canonical prefix for direct DefiLlama CoinGecko-ID price feeds (e.g. `dl:coingecko:bitcoin`).
pub const DEFILLAMA_COINGECKO_PREFIX: &str = "dl:coingecko:";

/// Parses a direct DefiLlama CoinGecko-ID input (`dl:coingecko:<id>`, `defillama:coingecko:<id>`,
/// or `coingecko:<id>`), returning `Some(Ok("dl:coingecko:<id>"))` when recognized and valid,
/// `Some(Err(...))` when prefixed as a DefiLlama/CoinGecko ID but malformed, or `None` otherwise.
#[must_use]
pub fn parse_defillama_input(raw: &str) -> Option<Result<String, ParseError>> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let id_part = lower
        .strip_prefix("dl:coingecko:")
        .or_else(|| lower.strip_prefix("defillama:coingecko:"))
        .or_else(|| lower.strip_prefix("coingecko:"))
        .or_else(|| {
            if lower.starts_with("dl:") || lower.starts_with("defillama:") {
                Some("")
            } else {
                None
            }
        })?;

    if is_valid_coingecko_id(id_part) {
        Some(Ok(format!("{DEFILLAMA_COINGECKO_PREFIX}{id_part}")))
    } else {
        Some(Err(ParseError::InvalidTicker {
            input: preview_input(trimmed),
        }))
    }
}

/// Extracts the validated CoinGecko coin ID from a canonical `dl:coingecko:<id>` symbol.
#[must_use]
pub fn parse_defillama_coingecko_id(symbol: &str) -> Option<&str> {
    let id = symbol.strip_prefix(DEFILLAMA_COINGECKO_PREFIX)?;
    is_valid_coingecko_id(id).then_some(id)
}

/// Formats a canonical `dl:coingecko:<id>` symbol when `cg_id` passes strict validation.
#[must_use]
pub fn canonical_defillama_coingecko_symbol(cg_id: &str) -> Option<String> {
    let lower = cg_id.trim().to_ascii_lowercase();
    is_valid_coingecko_id(&lower).then(|| format!("{DEFILLAMA_COINGECKO_PREFIX}{lower}"))
}

/// Builds a validated [`PriceSeries`] from merged on-chain bars and GeckoTerminal metadata.
///
/// # Errors
/// Returns [`ParseError::NoValidPrices`] if `bars` is empty.
pub fn build_onchain_price_series(
    asset: &OnChainAsset,
    meta: &GeckoTokenMeta,
    bars: Vec<DailyBar>,
) -> Result<PriceSeries, ParseError> {
    let symbol = asset.canonical_id();
    if bars.is_empty() {
        return Err(ParseError::NoValidPrices { symbol });
    }
    let name = format_onchain_display_name(asset.network, meta);
    let mut series = PriceSeries::new(symbol, name, Some("USD".to_string()), bars, 0);
    series.metadata.coingecko_id = meta
        .coingecko_coin_id
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|id| is_valid_coingecko_id(id));
    Ok(series)
}

/// Builds a validated [`PriceSeries`] from direct DefiLlama daily bars (`dl:coingecko:<id>`).
///
/// # Errors
/// Returns [`ParseError::NoValidPrices`] if `bars` is empty.
pub fn build_defillama_price_series(
    symbol: &str,
    coingecko_id: &str,
    bars: Vec<DailyBar>,
) -> Result<PriceSeries, ParseError> {
    if bars.is_empty() {
        return Err(ParseError::NoValidPrices {
            symbol: symbol.to_string(),
        });
    }
    let label = sanitize_metadata(&format!("DefiLlama ({coingecko_id})"), 120);
    let mut series = PriceSeries::new(
        symbol.to_string(),
        Some(label),
        Some("USD".to_string()),
        bars,
        0,
    );
    series.metadata.coingecko_id = Some(coingecko_id.to_string());
    Ok(series)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chain_addresses_aliases_and_preserves_solana_case() {
        let base = parse_onchain_input("Base:0x7afE438411ee3959C7De6f7fB76bf9C769320bA3")
            .expect("should recognize onchain prefix")
            .expect("valid base EVM address");
        assert_eq!(base.network, OnChainNetwork::Base);
        assert_eq!(
            base.canonical_id(),
            "base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3"
        );

        let v4_pool = parse_onchain_input(
            "BASE:0x7f36b7889aaf2268e8a39865f02451c102bf9070d94569034fc011d6349d9dd8",
        )
        .expect("should recognize v4 pool")
        .expect("valid 32-byte Uniswap v4 pool ID");
        assert_eq!(v4_pool.address.len(), 66);

        let sol = parse_onchain_input("sol:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v")
            .expect("should recognize sol alias")
            .expect("valid Solana base58 mint");
        assert_eq!(sol.network, OnChainNetwork::Solana);
        assert_eq!(
            sol.canonical_id(),
            "solana:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
        );

        let poly = parse_onchain_input("polygon:0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174")
            .expect("should recognize polygon")
            .expect("valid polygon address");
        assert_eq!(poly.network.canonical_slug(), "polygon");
        assert_eq!(poly.network.geckoterminal_id(), "polygon_pos");

        let rh = parse_onchain_input("rh:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca")
            .expect("should recognize robinhood alias")
            .expect("valid robinhood address");
        assert_eq!(rh.network, OnChainNetwork::Robinhood);
        assert_eq!(rh.network.geckoterminal_id(), "robinhood");
    }

    #[test]
    fn parses_dexscreener_and_geckoterminal_urls_and_rejects_malformed_inputs() {
        let dex = parse_onchain_input(
            "https://dexscreener.com/base/0x135bb6b7f4480cc698b0483182e780253db19f87?tab=chart",
        )
        .expect("should recognize DexScreener URL")
        .expect("valid DexScreener URL");
        assert_eq!(
            dex.canonical_id(),
            "base:0x135bb6b7f4480cc698b0483182e780253db19f87"
        );

        let gt = parse_onchain_input(
            "https://www.geckoterminal.com/robinhood/pools/0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca",
        )
        .expect("should recognize GeckoTerminal URL")
        .expect("valid GeckoTerminal URL");
        assert_eq!(
            gt.canonical_id(),
            "robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca"
        );

        // Plain tickers return None so traditional ticker validation runs
        assert!(parse_onchain_input("SPY").is_none());
        assert!(parse_onchain_input("BTC-USD").is_none());

        // Invalid chain, short EVM address, bad Base58 char '0', and untrusted URLs error out
        assert!(
            parse_onchain_input("fantom:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3")
                .unwrap()
                .is_err()
        );
        assert!(parse_onchain_input("base:0x1234").unwrap().is_err());
        assert!(
            parse_onchain_input("solana:00000000000000000000000000000000")
                .unwrap()
                .is_err()
        );
        assert!(
            parse_onchain_input(
                "https://evil.example/base/0x7afe438411ee3959c7de6f7fb76bf9c769320ba3"
            )
            .unwrap()
            .is_err()
        );
    }

    #[test]
    fn picks_primary_active_pool_and_ignores_zero_volume_spoofed_reserve_spam_pools() {
        let asset = OnChainAsset {
            network: OnChainNetwork::Base,
            address: "0x7afe438411ee3959c7de6f7fb76bf9c769320ba3".to_string(),
        };
        let body = r#"{
          "data": [
            {
              "attributes": {
                "address": "0x7f36b7889aaf2268e8a39865f02451c102bf9070d94569034fc011d6349d9dd8",
                "reserve_in_usd": "98105.87",
                "volume_usd": { "h24": "2612.16" }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x7afe438411ee3959c7de6f7fb76bf9c769320ba3" } },
                "quote_token": { "data": { "id": "base_0x4200000000000000000000000000000000000006" } }
              }
            },
            {
              "attributes": {
                "address": "0x135bb6b7f4480cc698b0483182e780253db19f87",
                "reserve_in_usd": "2393080.25",
                "volume_usd": { "h24": "0.0" }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x4fc59c42653e052c7ab5c8381f839e2d70504131" } },
                "quote_token": { "data": { "id": "base_0x7afe438411ee3959c7de6f7fb76bf9c769320ba3" } }
              }
            }
          ]
        }"#;

        let target = parse_geckoterminal_token_pools(&asset.canonical_id(), &asset, body)
            .expect("valid JSON")
            .expect("should pick active primary pool");
        assert_eq!(
            target.pool_address,
            "0x7f36b7889aaf2268e8a39865f02451c102bf9070d94569034fc011d6349d9dd8"
        );
        assert_eq!(target.token_side, PoolTokenSide::Base);
    }

    #[test]
    fn parses_geckoterminal_ohlcv_and_merges_strictly_earlier_defillama_backfill() {
        let asset = OnChainAsset {
            network: OnChainNetwork::Base,
            address: "0x7afe438411ee3959c7de6f7fb76bf9c769320ba3".to_string(),
        };
        let ohlcv_body = r#"{
          "data": {
            "attributes": {
              "ohlcv_list": [
                [1779148800, 0.000004, 0.000005, 0.000003, 0.0000042, 100000.0],
                [1779062400, 0.000003, 0.000004, 0.000002, 0.0000038, 90000.0]
              ]
            }
          },
          "meta": {
            "base": {
              "name": "Blocktronics",
              "symbol": "BLOCKTRONICS",
              "coingecko_coin_id": "blocktronics",
              "address": "0x7afe438411ee3959c7de6f7fb76bf9c769320ba3"
            }
          }
        }"#;
        let page =
            parse_geckoterminal_ohlcv("base:0x7afe", &asset, ohlcv_body).expect("valid OHLCV JSON");
        assert_eq!(page.raw_candle_count, 2);
        assert_eq!(page.earliest_timestamp, Some(1_779_062_400));
        assert_eq!(page.bars.len(), 2);
        assert_eq!(page.bars[0].date, "2026-05-18");
        assert_eq!(page.bars[1].date, "2026-05-19");
        assert_eq!(page.token_meta.symbol.as_deref(), Some("BLOCKTRONICS"));
        assert_eq!(
            page.token_meta.coingecko_coin_id.as_deref(),
            Some("blocktronics")
        );

        let llama_body = r#"{
          "coins": {
            "coingecko:blocktronics": {
              "prices": [
                {"timestamp": 1778976000, "price": 0.0000031},
                {"timestamp": 1779062400, "price": 0.0000099}
              ]
            }
          }
        }"#;
        let backfill = parse_defillama_chart("base:0x7afe", "blocktronics", llama_body)
            .expect("valid DefiLlama JSON");
        assert_eq!(backfill.earliest_timestamp, Some(1_778_976_000));
        let merged = merge_onchain_bars(page.bars, backfill.bars);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].date, "2026-05-17");
        assert!((merged[0].close - 0.0000031).abs() < 1e-12);
        // Overlapping 2026-05-18 keeps primary GeckoTerminal close, not DefiLlama's 0.0000099
        assert_eq!(merged[1].date, "2026-05-18");
        assert!((merged[1].close - 0.0000038).abs() < 1e-12);
    }

    #[test]
    fn coingecko_id_validation_caps_length_at_64_rejects_bare_dot_and_truncates_error_previews() {
        assert!(!is_valid_coingecko_id("."));
        assert!(!is_valid_coingecko_id(".."));
        assert!(!is_valid_coingecko_id("a..b"));
        assert!(is_valid_coingecko_id(&"a".repeat(64)));
        assert!(!is_valid_coingecko_id(&"a".repeat(65)));

        let oversized = format!("dl:coingecko:{}", "x".repeat(200));
        let err = parse_defillama_input(&oversized)
            .expect("dl:coingecko prefix must be recognized")
            .expect_err("oversized CoinGecko ID must be rejected");
        match err {
            ParseError::InvalidTicker { input } => assert!(input.len() <= 48),
            other => panic!("expected InvalidTicker, got {other:?}"),
        }
    }
}
