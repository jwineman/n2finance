//! Pure, I/O-free ticker search normalization, query encoding, and response parsers for
//! Yahoo Finance `/v1/finance/search` and GeckoTerminal `/api/v2/search/pools`.

use backtester_core::onchain::{OnChainNetwork, normalize_chain_address, parse_onchain_input};
use backtester_core::yahoo_parse::{normalize_ticker, sanitize_metadata};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAX_QUERY_LEN: usize = 64;
const MAX_YAHOO_RESULTS: usize = 8;
const MAX_ONCHAIN_RESULTS: usize = 5;
const MAX_COMBINED_RESULTS: usize = 10;
const MAX_ONCHAIN_DISPLAY_LEN: usize = 16;
const MIN_ONCHAIN_RESERVE_USD: f64 = 5_000.0;
const MIN_UNVERIFIED_RESERVE_USD: f64 = 25_000.0;
const MAX_UNVERIFIED_RESERVE_USD: f64 = 50_000_000.0;
const MIN_UNVERIFIED_VOLUME_24H: f64 = 5_000.0;
const MIN_UNVERIFIED_TRADERS_24H: u64 = 15;

/// High-level asset category shown in autocomplete badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts-export"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum SearchAssetKind {
    Etf,
    Equity,
    MutualFund,
    Index,
    Crypto,
    OnChain,
}

/// Unified autocomplete suggestion returned by `GET /api/search`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts-export"), derive(ts_rs::TS))]
pub struct TickerSearchResult {
    /// Canonical value written into the portfolio/benchmark field (`VTI`, `HYPE32196-USD`, `base:0x...`).
    pub symbol: String,
    /// Short ticker display label (`VTI`, `HYPE32196-USD`, `DRV`).
    pub display: String,
    /// Human-readable asset name (`Vanguard Total Stock Market ETF`, `Hyperliquid USD`, `DRV / USDC`).
    pub name: String,
    pub asset_kind: SearchAssetKind,
    /// Exchange or blockchain network badge (`NYSEArca`, `CCC`, `Base`, `Solana`, `Robinhood`).
    pub exchange: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts-export"), ts(optional))]
    pub liquidity_usd: Option<f64>,
}

/// JSON response envelope for `GET /api/search?q=...`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts-export"), derive(ts_rs::TS))]
pub struct TickerSearchResponse {
    pub query: String,
    pub results: Vec<TickerSearchResult>,
}

/// Sanitizes and normalizes a raw search query string.
///
/// Strips ASCII control characters, collapses repeated whitespace, and enforces `1..=64` chars.
#[must_use]
pub fn normalize_search_query(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if cleaned.is_empty() || cleaned.len() > MAX_QUERY_LEN {
        return None;
    }
    Some(cleaned)
}

/// RFC 3986 percent-encoding for a query parameter value so arbitrary user characters (`&`, `#`,
/// `?`, `/`, spaces) can never alter upstream query structure.
#[must_use]
pub fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

const fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}

#[derive(Debug, Deserialize)]
struct YahooSearchPayload {
    #[serde(default)]
    quotes: Vec<YahooSearchQuote>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct YahooSearchQuote {
    symbol: Option<String>,
    shortname: Option<String>,
    longname: Option<String>,
    quote_type: Option<String>,
    exch_disp: Option<String>,
    exchange: Option<String>,
}

/// Strips Yahoo Finance's `-USD` currency pair suffix and 4+ digit CoinMarketCap numeric IDs
/// from crypto symbols for clean UI display (`BTC-USD` -> `BTC`, `HYPE32196-USD` -> `HYPE`,
/// `DRV35014-USD` -> `DRV`), while preserving real numeric tickers like `1INCH-USD` -> `1INCH`
/// and `C98-USD` -> `C98`.
#[must_use]
pub fn clean_crypto_display(symbol: &str) -> String {
    let Some(base) = symbol
        .strip_suffix("-USD")
        .or_else(|| symbol.strip_suffix("-usd"))
    else {
        return symbol.to_string();
    };
    let digit_count = base.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digit_count >= 4 {
        let prefix = &base[..base.len() - digit_count];
        if prefix.bytes().any(|b| b.is_ascii_alphabetic()) {
            return prefix.to_ascii_uppercase();
        }
    }
    base.to_ascii_uppercase()
}

/// Parses Yahoo Finance `/v1/finance/search` JSON into validated [`TickerSearchResult`] entries.
#[must_use]
pub fn parse_yahoo_search_json(body: &str) -> Vec<TickerSearchResult> {
    let Ok(payload) = serde_json::from_str::<YahooSearchPayload>(body) else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    let mut results = Vec::new();

    for quote in payload.quotes {
        let Some(raw_sym) = quote.symbol.as_deref() else {
            continue;
        };
        let Ok(symbol) = normalize_ticker(raw_sym) else {
            continue;
        };
        let asset_kind = match quote
            .quote_type
            .as_deref()
            .map(str::to_ascii_uppercase)
            .as_deref()
        {
            Some("ETF") => SearchAssetKind::Etf,
            Some("EQUITY") => SearchAssetKind::Equity,
            Some("MUTUALFUND") => SearchAssetKind::MutualFund,
            Some("INDEX") => SearchAssetKind::Index,
            Some("CRYPTOCURRENCY") => SearchAssetKind::Crypto,
            _ => continue,
        };
        if !seen.insert(symbol.clone()) {
            continue;
        }

        let name = quote
            .shortname
            .or(quote.longname)
            .map(|s| sanitize_metadata(&s, 96))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| symbol.clone());
        let exchange = quote
            .exch_disp
            .or(quote.exchange)
            .map(|s| sanitize_metadata(&s, 24))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| match asset_kind {
                SearchAssetKind::Crypto => "Crypto".to_string(),
                _ => "Market".to_string(),
            });

        let display = match asset_kind {
            SearchAssetKind::Crypto => clean_crypto_display(&symbol),
            _ => symbol.clone(),
        };
        results.push(TickerSearchResult {
            display,
            symbol,
            name,
            asset_kind,
            exchange,
            liquidity_usd: None,
        });
        if results.len() >= MAX_YAHOO_RESULTS {
            break;
        }
    }

    results
}

#[derive(Debug, Deserialize)]
struct GeckoSearchPayload {
    #[serde(default)]
    data: Vec<GeckoSearchPool>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchPool {
    attributes: Option<GeckoSearchPoolAttrs>,
    relationships: Option<GeckoSearchPoolRels>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchPoolAttrs {
    name: Option<String>,
    market_cap_usd: Option<String>,
    reserve_in_usd: Option<String>,
    volume_usd: Option<GeckoSearchVolume>,
    transactions: Option<GeckoSearchTransactions>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchVolume {
    h24: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchTransactions {
    h24: Option<GeckoSearchTxWindow>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchTxWindow {
    unique_traders: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchPoolRels {
    base_token: Option<GeckoSearchRelRef>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchRelRef {
    data: Option<GeckoSearchRelData>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchRelData {
    id: Option<String>,
}

fn parse_gecko_token_id(id: &str) -> Option<(OnChainNetwork, String)> {
    // GeckoTerminal token IDs have the form `{gt_network}_{address}` (note `polygon_pos_0x...`
    // contains an underscore inside the network slug, so match against known prefixes explicitly).
    const NETWORKS: [OnChainNetwork; 7] = [
        OnChainNetwork::Base,
        OnChainNetwork::Ethereum,
        OnChainNetwork::Solana,
        OnChainNetwork::Arbitrum,
        OnChainNetwork::Polygon,
        OnChainNetwork::Bsc,
        OnChainNetwork::Robinhood,
    ];
    for network in NETWORKS {
        let prefix = format!("{}_", network.geckoterminal_id());
        if let Some(raw_addr) = id.strip_prefix(&prefix) {
            let addr = normalize_chain_address(network, raw_addr)?;
            return Some((network, addr));
        }
    }
    None
}

fn is_clean_onchain_symbol(display: &str) -> bool {
    !display.is_empty()
        && display.len() <= MAX_ONCHAIN_DISPLAY_LEN
        && !display.starts_with('$')
        && !display.contains(',')
        && !display.chars().any(char::is_whitespace)
}

#[derive(Debug)]
struct OnChainCandidate {
    verified_mcap: bool,
    unique_traders: u64,
    volume_24h: f64,
    reserve_usd: f64,
    result: TickerSearchResult,
}

impl OnChainCandidate {
    fn outranks(&self, other: &Self) -> bool {
        (
            self.verified_mcap,
            self.unique_traders,
            self.volume_24h.to_bits(),
            self.reserve_usd.to_bits(),
        ) != (
            other.verified_mcap,
            other.unique_traders,
            other.volume_24h.to_bits(),
            other.reserve_usd.to_bits(),
        ) && self.cmp_quality(other).is_gt()
    }

    fn cmp_quality(&self, other: &Self) -> std::cmp::Ordering {
        self.verified_mcap
            .cmp(&other.verified_mcap)
            .then_with(|| self.unique_traders.cmp(&other.unique_traders))
            .then_with(|| self.volume_24h.total_cmp(&other.volume_24h))
            .then_with(|| self.reserve_usd.total_cmp(&other.reserve_usd))
    }
}

/// Parses GeckoTerminal `/api/v2/search/pools` JSON into deduplicated, allowlisted on-chain
/// [`TickerSearchResult`] entries, filtering out dust/spam/spoofed wash pools and ranking
/// CoinGecko-verified tokens with organic trader breadth first.
#[must_use]
pub fn parse_geckoterminal_search_pools_json(body: &str) -> Vec<TickerSearchResult> {
    let Ok(payload) = serde_json::from_str::<GeckoSearchPayload>(body) else {
        return Vec::new();
    };

    // Deduplicate pools by canonical `{network}:{token_address}`, keeping the highest-quality pool
    // so multi-pool tokens appear once per chain.
    let mut best_by_symbol: HashMap<String, OnChainCandidate> = HashMap::new();

    for pool in payload.data {
        let Some(attrs) = pool.attributes else {
            continue;
        };
        let Some(token_id) = pool
            .relationships
            .and_then(|r| r.base_token)
            .and_then(|b| b.data)
            .and_then(|d| d.id)
        else {
            continue;
        };
        let Some((network, address)) = parse_gecko_token_id(&token_id) else {
            continue;
        };

        let verified_mcap = attrs
            .market_cap_usd
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|v| v.is_finite() && v > 0.0);
        let reserve_usd = attrs
            .reserve_in_usd
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        let volume_24h = attrs
            .volume_usd
            .and_then(|v| v.h24)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0);
        let unique_traders_opt = attrs
            .transactions
            .and_then(|t| t.h24)
            .and_then(|w| w.unique_traders);
        let unique_traders = unique_traders_opt.unwrap_or(0);

        // Drop illiquid dust pools regardless of listing status.
        if reserve_usd < MIN_ONCHAIN_RESERVE_USD {
            continue;
        }
        // Unverified (non-CoinGecko) pools must pass stricter activity & spoofed-reserve checks
        // to filter out wash-traded copycat tokens claiming fake $100M+ liquidity.
        if !verified_mcap {
            let too_few_traders =
                unique_traders_opt.is_some_and(|traders| traders < MIN_UNVERIFIED_TRADERS_24H);
            if reserve_usd < MIN_UNVERIFIED_RESERVE_USD
                || reserve_usd > MAX_UNVERIFIED_RESERVE_USD
                || volume_24h < MIN_UNVERIFIED_VOLUME_24H
                || too_few_traders
            {
                continue;
            }
        }

        let pair_name = attrs
            .name
            .as_deref()
            .map(|s| sanitize_metadata(s, 64))
            .unwrap_or_default();
        let display = pair_name
            .split('/')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| sanitize_metadata(s, 24))
            .unwrap_or_else(|| {
                if address.len() > 12 {
                    format!("{}…{}", &address[..6], &address[address.len() - 4..])
                } else {
                    address.clone()
                }
            });
        if !is_clean_onchain_symbol(&display) {
            continue;
        }

        let canonical = format!("{}:{address}", network.canonical_slug());
        let short_addr = if address.len() > 12 {
            format!("{}…{}", &address[..6], &address[address.len() - 4..])
        } else {
            address.clone()
        };
        let candidate = OnChainCandidate {
            verified_mcap,
            unique_traders,
            volume_24h,
            reserve_usd,
            result: TickerSearchResult {
                symbol: canonical.clone(),
                display: display.clone(),
                name: format!("{display} ({short_addr})"),
                asset_kind: SearchAssetKind::OnChain,
                exchange: network.display_name().to_string(),
                liquidity_usd: (reserve_usd > 0.0).then_some(reserve_usd),
            },
        };

        let should_replace = best_by_symbol
            .get(&canonical)
            .is_none_or(|prev| candidate.outranks(prev));
        if should_replace {
            best_by_symbol.insert(canonical, candidate);
        }
    }

    let mut ranked: Vec<OnChainCandidate> = best_by_symbol.into_values().collect();
    ranked.sort_by(|a, b| {
        b.cmp_quality(a)
            .then_with(|| a.result.symbol.cmp(&b.result.symbol))
    });
    ranked
        .into_iter()
        .take(MAX_ONCHAIN_RESULTS)
        .map(|candidate| candidate.result)
        .collect()
}

/// Returns true if `display` is an exact match for `query_upper`, including Yahoo's
/// `{TICKER}-USD` and `{TICKER}<cmc_id>-USD` crypto symbols (e.g. `HYPE32196-USD`, `DRV35014-USD`).
fn is_exact_yahoo_match(display: &str, query_upper: &str) -> bool {
    if display.eq_ignore_ascii_case(query_upper) {
        return true;
    }
    let Some(base) = display
        .strip_suffix("-USD")
        .or_else(|| display.strip_suffix("-usd"))
    else {
        return false;
    };
    let trimmed_digits = base.trim_end_matches(|c: char| c.is_ascii_digit());
    base.eq_ignore_ascii_case(query_upper)
        || (!trimmed_digits.is_empty() && trimmed_digits.eq_ignore_ascii_case(query_upper))
}

fn is_direct_exact_yahoo_match(display: &str, query_upper: &str) -> bool {
    display.eq_ignore_ascii_case(query_upper)
        || display.eq_ignore_ascii_case(&format!("{query_upper}-USD"))
}

/// Classifies whether a Yahoo Finance listing belongs to a primary US exchange or major spot
/// crypto feed rather than a foreign exchange (`.TO`, `.PA`, `.L`, `.BO`, `.SZ`) or OTC market.
fn is_primary_yahoo_listing(item: &TickerSearchResult) -> bool {
    if let Some((_, suffix)) = item.symbol.rsplit_once('.') {
        // US share classes use a single letter (`BRK.B`, `BF.B`); longer or foreign suffixes
        // (`.TO`, `.PA`, `.BO`, `.NS`, `.SZ`, `.KL`, `.TWO`) indicate non-US exchanges.
        if suffix.len() != 1 || !suffix.chars().all(|c| c.is_ascii_alphabetic()) {
            return false;
        }
        // Single-letter foreign suffixes like `.L` (London), `.F` (Frankfurt), `.T` (Tokyo),
        // `.V` (TSX Venture) are distinguished by the exchange allowlist below.
    }

    matches!(
        item.exchange.to_ascii_uppercase().as_str(),
        "NYSE"
            | "NYSEARCA"
            | "NYSE MKT"
            | "NYSE AMERICAN"
            | "NASDAQ"
            | "NASDAQGS"
            | "NASDAQGM"
            | "NASDAQCM"
            | "BATS"
            | "BATS TRADING"
            | "CBOE"
            | "CBOE US"
            | "CCC"
            | "CRYPTO"
            | "SNP"
            | "DJI"
            | "NIM"
            | "NYSE INDICES"
            | "MARKET"
    )
}

fn is_relevant_onchain_display(display: &str, query_upper: &str) -> bool {
    let display_upper = display.to_ascii_uppercase();
    display_upper.contains(query_upper)
        || (display_upper.len() >= 3 && query_upper.starts_with(&display_upper))
}

/// Declarative ranking tier for non-address autocomplete queries (ordered highest to lowest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MergeTier {
    /// Exact match on a primary US exchange or spot crypto (`VTI`, `SPY`, `BTC-USD`, `HYPE32196-USD`).
    PrimaryExact,
    /// Primary US ETF/Equity/Crypto whose ticker starts with the query (`VTIP`, `SPYM`, `BTCI`).
    PrimaryPrefixCore,
    /// Primary US MutualFund/Index whose ticker starts with the query (`VTIAX`, `VTSAX`).
    PrimaryPrefixOther,
    /// Primary US listing whose ticker contains the query (`TQQQ`, `SQQQ`, `GBTC`).
    PrimaryTickerSubstring,
    /// Exact-symbol on-chain DEX token (`AERO` on Base, `DRV` on Base, `BLOCKTRONICS`).
    OnChainExact,
    /// Primary US listing matching only by company/fund name (`GE`, `AVAV`, `QLD`, `BHYP`).
    PrimaryNameMatch,
    /// Foreign exchange or OTC market listing (`BTCC-B.TO`, `DBMF.L`, `CLSEL.BO`, `GDERF`).
    SecondaryMarket,
    /// Non-exact relevant on-chain token (`cbBTC`, `WBTC`, `wstETH`).
    OnChainOther,
}

/// Merges Yahoo Finance and GeckoTerminal search hits into a single ranked list.
///
/// Prioritizes primary US exchanges and exact spot crypto ahead of tokenized/on-chain pools,
/// foreign exchanges, and OTC listings (while flipping to on-chain first when the query is an
/// explicit `chain:address`, `0x…` address, or explorer URL), capped at 10 unique symbols.
#[must_use]
pub fn merge_search_results(
    query: &str,
    yahoo: Vec<TickerSearchResult>,
    onchain: Vec<TickerSearchResult>,
) -> Vec<TickerSearchResult> {
    let query_upper = query.trim().to_ascii_uppercase();
    let is_onchain_query = parse_onchain_input(query).is_some()
        || query.trim().starts_with("0x")
        || query.trim().starts_with("0X");

    if is_onchain_query {
        let mut seen = HashSet::new();
        return onchain
            .into_iter()
            .chain(yahoo)
            .filter(|item| seen.insert(item.symbol.clone()))
            .take(MAX_COMBINED_RESULTS)
            .collect();
    }

    let mut ranked: Vec<(MergeTier, u8, usize, TickerSearchResult)> =
        Vec::with_capacity(yahoo.len() + onchain.len());

    for (idx, item) in yahoo.into_iter().enumerate() {
        let is_primary = is_primary_yahoo_listing(&item);
        let (tier, subtier) = if !is_primary {
            let sub = if is_exact_yahoo_match(&item.symbol, &query_upper) {
                0
            } else {
                1
            };
            (MergeTier::SecondaryMarket, sub)
        } else if is_exact_yahoo_match(&item.symbol, &query_upper) {
            let sub = if is_direct_exact_yahoo_match(&item.symbol, &query_upper) {
                0
            } else {
                1
            };
            (MergeTier::PrimaryExact, sub)
        } else if item.display.to_ascii_uppercase().starts_with(&query_upper)
            || item.symbol.to_ascii_uppercase().starts_with(&query_upper)
        {
            let tier = match item.asset_kind {
                SearchAssetKind::Etf | SearchAssetKind::Equity | SearchAssetKind::Crypto => {
                    MergeTier::PrimaryPrefixCore
                }
                SearchAssetKind::MutualFund | SearchAssetKind::Index | SearchAssetKind::OnChain => {
                    MergeTier::PrimaryPrefixOther
                }
            };
            (tier, 0)
        } else if item.display.to_ascii_uppercase().contains(&query_upper)
            || item.symbol.to_ascii_uppercase().contains(&query_upper)
        {
            (MergeTier::PrimaryTickerSubstring, 0)
        } else {
            (MergeTier::PrimaryNameMatch, 0)
        };
        ranked.push((tier, subtier, idx, item));
    }

    for (idx, item) in onchain.into_iter().enumerate() {
        if !is_relevant_onchain_display(&item.display, &query_upper) {
            continue;
        }
        let tier = if item.display.eq_ignore_ascii_case(&query_upper) {
            MergeTier::OnChainExact
        } else {
            MergeTier::OnChainOther
        };
        ranked.push((tier, 0, idx, item));
    }

    ranked.sort_by_key(|(tier, subtier, idx, _)| (*tier, *subtier, *idx));

    let mut seen = HashSet::new();
    ranked
        .into_iter()
        .map(|(_, _, _, item)| item)
        .filter(|item| seen.insert(item.symbol.clone()))
        .take(MAX_COMBINED_RESULTS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_percent_encodes_search_queries_safely() {
        assert_eq!(normalize_search_query("  vti  "), Some("vti".to_string()));
        assert_eq!(
            normalize_search_query("hyper\n\tliquid   usd"),
            Some("hyperliquid usd".to_string())
        );
        assert_eq!(normalize_search_query("   "), None);
        assert_eq!(normalize_search_query(&"a".repeat(65)), None);

        assert_eq!(
            encode_query_component("HYPE&evil=1#frag"),
            "HYPE%26evil%3D1%23frag"
        );
        assert_eq!(encode_query_component("BTC-USD"), "BTC-USD");
    }

    #[test]
    fn parses_yahoo_search_quotes_and_filters_unsupported_types() {
        let body = r#"{
          "quotes": [
            {
              "symbol": "HYPE32196-USD",
              "shortname": "Hyperliquid USD",
              "quoteType": "CRYPTOCURRENCY",
              "exchDisp": "CCC"
            },
            {
              "symbol": "BHYP",
              "shortname": "BITWISE HYPERLIQUID ETF",
              "quoteType": "ETF",
              "exchDisp": "NYSEArca"
            },
            {
              "symbol": "IGNORED_FUTURE",
              "shortname": "Some Future",
              "quoteType": "FUTURE",
              "exchDisp": "CME"
            },
            {
              "symbol": "IDX-RESERVED",
              "shortname": "Bad Internal Prefix",
              "quoteType": "EQUITY"
            }
          ]
        }"#;

        let parsed = parse_yahoo_search_json(body);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].symbol, "HYPE32196-USD");
        assert_eq!(parsed[0].display, "HYPE");
        assert_eq!(parsed[0].asset_kind, SearchAssetKind::Crypto);
        assert_eq!(parsed[1].symbol, "BHYP");
        assert_eq!(parsed[1].display, "BHYP");
        assert_eq!(parsed[1].asset_kind, SearchAssetKind::Etf);

        assert_eq!(clean_crypto_display("BTC-USD"), "BTC");
        assert_eq!(clean_crypto_display("ETH-USD"), "ETH");
        assert_eq!(clean_crypto_display("SOL-USD"), "SOL");
        assert_eq!(clean_crypto_display("HYPE32196-USD"), "HYPE");
        assert_eq!(clean_crypto_display("DRV35014-USD"), "DRV");
        assert_eq!(clean_crypto_display("1INCH-USD"), "1INCH");
        assert_eq!(clean_crypto_display("C98-USD"), "C98");
    }

    #[test]
    fn parses_geckoterminal_search_pools_filtering_chains_deduping_and_dropping_dust_spam() {
        let body = r#"{
          "data": [
            {
              "attributes": {
                "name": "DRV / USDC 0.023%",
                "reserve_in_usd": "1298712.17",
                "volume_usd": { "h24": "469038.57" }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083" } }
              }
            },
            {
              "attributes": {
                "name": "DRV / WETH",
                "reserve_in_usd": "8038.80",
                "volume_usd": { "h24": "279.73" }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083" } }
              }
            },
            {
              "attributes": {
                "name": "DRV / USDC",
                "reserve_in_usd": "100000.0",
                "volume_usd": { "h24": "50000.0" }
              },
              "relationships": {
                "base_token": { "data": { "id": "hyperliquid_0x0896dbb30344c65b8727f41c3fe9ef62" } }
              }
            },
            {
              "attributes": {
                "name": "SPAM / USDC",
                "reserve_in_usd": "12.0",
                "volume_usd": { "h24": "0.0" }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x1111111111111111111111111111111111111111" } }
              }
            },
            {
              "attributes": {
                "name": "USDC / WMATIC",
                "reserve_in_usd": "500000.0",
                "volume_usd": { "h24": "250000.0" }
              },
              "relationships": {
                "base_token": { "data": { "id": "polygon_pos_0x2791bca1f2de4661ed88a30c99a7a9449aa84174" } }
              }
            }
          ]
        }"#;

        let parsed = parse_geckoterminal_search_pools_json(body);
        // Hyperliquid chain (not allowlisted) and dust SPAM pool are dropped; Base DRV is deduped.
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].symbol,
            "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"
        );
        assert_eq!(parsed[0].display, "DRV");
        assert_eq!(parsed[0].exchange, "Base");
        assert_eq!(parsed[0].liquidity_usd, Some(1_298_712.17));
        assert_eq!(
            parsed[1].symbol,
            "polygon:0x2791bca1f2de4661ed88a30c99a7a9449aa84174"
        );
        assert_eq!(parsed[1].exchange, "Polygon");
    }

    #[test]
    fn merges_yahoo_and_onchain_prioritizing_exact_ticker_matches() {
        let yahoo = vec![
            TickerSearchResult {
                symbol: "BTC".to_string(),
                display: "BTC".to_string(),
                name: "Grayscale Bitcoin Mini Trust".to_string(),
                asset_kind: SearchAssetKind::Etf,
                exchange: "NYSEArca".to_string(),
                liquidity_usd: None,
            },
            TickerSearchResult {
                symbol: "BTC-USD".to_string(),
                display: "BTC-USD".to_string(),
                name: "Bitcoin USD".to_string(),
                asset_kind: SearchAssetKind::Crypto,
                exchange: "CCC".to_string(),
                liquidity_usd: None,
            },
        ];
        let onchain = vec![TickerSearchResult {
            symbol: "base:0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf".to_string(),
            display: "cbBTC".to_string(),
            name: "cbBTC (0xcbb7…33bf)".to_string(),
            asset_kind: SearchAssetKind::OnChain,
            exchange: "Base".to_string(),
            liquidity_usd: Some(6_300_000.0),
        }];

        let merged = merge_search_results("BTC", yahoo, onchain);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].symbol, "BTC");
        assert_eq!(merged[1].symbol, "BTC-USD");
        assert_eq!(
            merged[2].symbol,
            "base:0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf"
        );

        // Yahoo CMC-ID-suffixed crypto tickers (e.g. HYPE32196-USD) rank ahead of copycat pools.
        let hype_merged = merge_search_results(
            "HYPE",
            vec![TickerSearchResult {
                symbol: "HYPE32196-USD".to_string(),
                display: "HYPE32196-USD".to_string(),
                name: "Hyperliquid USD".to_string(),
                asset_kind: SearchAssetKind::Crypto,
                exchange: "CCC".to_string(),
                liquidity_usd: None,
            }],
            vec![TickerSearchResult {
                symbol: "base:0xef2e62e90b4feab60f237354d0c4f779dc71b592".to_string(),
                display: "HYPE".to_string(),
                name: "HYPE (0xef2e…b592)".to_string(),
                asset_kind: SearchAssetKind::OnChain,
                exchange: "Base".to_string(),
                liquidity_usd: Some(122_000_000.0),
            }],
        );
        assert_eq!(hype_merged[0].symbol, "HYPE32196-USD");
        assert_eq!(
            hype_merged[1].symbol,
            "base:0xef2e62e90b4feab60f237354d0c4f779dc71b592"
        );
    }

    #[test]
    fn geckoterminal_drops_spam_dust_and_spoofed_wash_pools_and_ranks_verified_first() {
        let body = r#"{
          "data": [
            {
              "attributes": {
                "name": "HYPE / USDC",
                "market_cap_usd": null,
                "reserve_in_usd": "1225578501.72",
                "volume_usd": { "h24": "703377.79" },
                "transactions": { "h24": { "unique_traders": 4 } }
              },
              "relationships": {
                "base_token": { "data": { "id": "solana_5tgEgAD3PDvBAd7EXtg2sPbGiwRdwhL3J7TnZDnCeTsC" } }
              }
            },
            {
              "attributes": {
                "name": "AERO / USDC",
                "market_cap_usd": null,
                "reserve_in_usd": "2436106.09",
                "volume_usd": { "h24": "250000.0" },
                "transactions": { "h24": { "unique_traders": 25 } }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee" } }
              }
            },
            {
              "attributes": {
                "name": "AERO / USDC",
                "market_cap_usd": "57749870.33",
                "reserve_in_usd": "2375519.36",
                "volume_usd": { "h24": "92804.75" },
                "transactions": { "h24": { "unique_traders": 229 } }
              },
              "relationships": {
                "base_token": { "data": { "id": "base_0x940181a94a35a4569e4529a3cdfb74e38fd98631" } }
              }
            },
            {
              "attributes": {
                "name": "AAAP,AACG,AACI,AACIU,AAC / WETH",
                "market_cap_usd": null,
                "reserve_in_usd": "5056.08",
                "volume_usd": { "h24": "1200.0" },
                "transactions": { "h24": { "unique_traders": 2 } }
              },
              "relationships": {
                "base_token": { "data": { "id": "robinhood_0x94035f1d8932130464f5a55c11a7f80c8accb801" } }
              }
            },
            {
              "attributes": {
                "name": "$CASH / SOL",
                "market_cap_usd": null,
                "reserve_in_usd": "0.08",
                "volume_usd": { "h24": "50.0" },
                "transactions": { "h24": { "unique_traders": 20 } }
              },
              "relationships": {
                "base_token": { "data": { "id": "solana_Vti551RPpi5ncX7zY98vGMrSv35M2LtQqyJaiDmbC3Y" } }
              }
            }
          ]
        }"#;

        let parsed = parse_geckoterminal_search_pools_json(body);
        // Spoofed $1.22B HYPE wash pool (4 traders, no market cap), comma-stuffed spam symbol,
        // and $0.08 dust are all dropped; verified Aerodrome AERO outranks unverified copycat AERO.
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].symbol,
            "base:0x940181a94a35a4569e4529a3cdfb74e38fd98631"
        );
        assert_eq!(
            parsed[1].symbol,
            "base:0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee"
        );
    }

    #[test]
    fn merge_ranks_primary_us_listings_above_foreign_otc_and_onchain_and_drops_address_collisions()
    {
        // Primary US ETFs/Equities beat foreign/OTC listings and tokenized on-chain copies
        let spy_merged = merge_search_results(
            "SPY",
            vec![
                TickerSearchResult {
                    symbol: "SPY".to_string(),
                    display: "SPY".to_string(),
                    name: "SPDR S&P 500 ETF Trust".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "NYSEArca".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "SPYM".to_string(),
                    display: "SPYM".to_string(),
                    name: "SPDR Portfolio S&P 500".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "NYSEArca".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "SPY.TO".to_string(),
                    display: "SPY.TO".to_string(),
                    name: "SPY Foreign".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "Toronto".to_string(),
                    liquidity_usd: None,
                },
            ],
            vec![
                TickerSearchResult {
                    symbol: "robinhood:0x117cc2133c37b721f49de2a7a74833232b3b4c0c".to_string(),
                    display: "SPY".to_string(),
                    name: "SPY (0x117c…4c0c)".to_string(),
                    asset_kind: SearchAssetKind::OnChain,
                    exchange: "Robinhood".to_string(),
                    liquidity_usd: Some(680_000.0),
                },
                TickerSearchResult {
                    symbol: "solana:3b7NKxxr9BEMGXKkkSvFJzkxeqQTesCMLh13uP4kpump".to_string(),
                    display: "AyyLMAO".to_string(),
                    name: "AyyLMAO (3b7NKx…pump)".to_string(),
                    asset_kind: SearchAssetKind::OnChain,
                    exchange: "Solana".to_string(),
                    liquidity_usd: Some(50_000.0),
                },
            ],
        );

        let symbols: Vec<&str> = spy_merged.iter().map(|r| r.symbol.as_str()).collect();
        assert_eq!(
            symbols,
            vec![
                "SPY",
                "SPYM",
                "robinhood:0x117cc2133c37b721f49de2a7a74833232b3b4c0c",
                "SPY.TO",
            ]
        );

        // Foreign Toronto listings drop below US ETFs for BTC while keeping cbBTC
        let btc_merged = merge_search_results(
            "BTC",
            vec![
                TickerSearchResult {
                    symbol: "BTC-USD".to_string(),
                    display: "BTC-USD".to_string(),
                    name: "Bitcoin USD".to_string(),
                    asset_kind: SearchAssetKind::Crypto,
                    exchange: "CCC".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "BTCC-B.TO".to_string(),
                    display: "BTCC-B.TO".to_string(),
                    name: "Purpose Bitcoin ETF".to_string(),
                    asset_kind: SearchAssetKind::Equity,
                    exchange: "Toronto".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "GBTC".to_string(),
                    display: "GBTC".to_string(),
                    name: "Grayscale Bitcoin Trust".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "NYSEArca".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "BTCI".to_string(),
                    display: "BTCI".to_string(),
                    name: "NEOS Bitcoin High Income ETF".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "BATS Trading".to_string(),
                    liquidity_usd: None,
                },
            ],
            vec![TickerSearchResult {
                symbol: "base:0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf".to_string(),
                display: "cbBTC".to_string(),
                name: "cbBTC (0xcbb7…33bf)".to_string(),
                asset_kind: SearchAssetKind::OnChain,
                exchange: "Base".to_string(),
                liquidity_usd: Some(6_343_331.0),
            }],
        );
        let btc_symbols: Vec<&str> = btc_merged.iter().map(|r| r.symbol.as_str()).collect();
        assert_eq!(
            btc_symbols,
            vec![
                "BTC-USD",
                "BTCI",
                "GBTC",
                "BTCC-B.TO",
                "base:0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf",
            ]
        );

        // Primary US ticker-substring ETFs (TQQQ) outrank tokenized QQQ, while exact on-chain
        // tokens (AERO on Base) still outrank company-name-only equities (GE Aerospace).
        let qqq_merged = merge_search_results(
            "QQQ",
            vec![
                TickerSearchResult {
                    symbol: "QQQ".to_string(),
                    display: "QQQ".to_string(),
                    name: "Invesco QQQ Trust".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "NASDAQ".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "TQQQ".to_string(),
                    display: "TQQQ".to_string(),
                    name: "ProShares UltraPro QQQ".to_string(),
                    asset_kind: SearchAssetKind::Etf,
                    exchange: "NASDAQ".to_string(),
                    liquidity_usd: None,
                },
            ],
            vec![TickerSearchResult {
                symbol: "robinhood:0xd5f3879160bc7c32ebb4dc785f8a4f505888de68".to_string(),
                display: "QQQ".to_string(),
                name: "QQQ (0xd5f3…de68)".to_string(),
                asset_kind: SearchAssetKind::OnChain,
                exchange: "Robinhood".to_string(),
                liquidity_usd: Some(412_000.0),
            }],
        );
        let qqq_symbols: Vec<&str> = qqq_merged.iter().map(|r| r.symbol.as_str()).collect();
        assert_eq!(
            qqq_symbols,
            vec![
                "QQQ",
                "TQQQ",
                "robinhood:0xd5f3879160bc7c32ebb4dc785f8a4f505888de68",
            ]
        );

        let aero_merged = merge_search_results(
            "AERO",
            vec![
                TickerSearchResult {
                    symbol: "AERO".to_string(),
                    display: "AERO".to_string(),
                    name: "Grupo Aeromexico".to_string(),
                    asset_kind: SearchAssetKind::Equity,
                    exchange: "NYSE".to_string(),
                    liquidity_usd: None,
                },
                TickerSearchResult {
                    symbol: "GE".to_string(),
                    display: "GE".to_string(),
                    name: "GE Aerospace".to_string(),
                    asset_kind: SearchAssetKind::Equity,
                    exchange: "NYSE".to_string(),
                    liquidity_usd: None,
                },
            ],
            vec![TickerSearchResult {
                symbol: "base:0x940181a94a35a4569e4529a3cdfb74e38fd98631".to_string(),
                display: "AERO".to_string(),
                name: "AERO (0x9401…8631)".to_string(),
                asset_kind: SearchAssetKind::OnChain,
                exchange: "Base".to_string(),
                liquidity_usd: Some(2_375_519.0),
            }],
        );
        let aero_symbols: Vec<&str> = aero_merged.iter().map(|r| r.symbol.as_str()).collect();
        assert_eq!(
            aero_symbols,
            vec![
                "AERO",
                "base:0x940181a94a35a4569e4529a3cdfb74e38fd98631",
                "GE",
            ]
        );
    }
}
