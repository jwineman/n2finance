//! Pure, I/O-free ticker search normalization, query encoding, and response parsers for
//! Yahoo Finance `/v1/finance/search` and GeckoTerminal `/api/v2/search/pools`.

use crate::onchain::{OnChainNetwork, normalize_chain_address, parse_onchain_input};
use crate::yahoo_parse::{normalize_ticker, sanitize_metadata};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAX_QUERY_LEN: usize = 64;
const MAX_YAHOO_RESULTS: usize = 6;
const MAX_ONCHAIN_RESULTS: usize = 5;
const MAX_COMBINED_RESULTS: usize = 10;

/// High-level asset category shown in autocomplete badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub liquidity_usd: Option<f64>,
}

/// JSON response envelope for `GET /api/search?q=...`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

        results.push(TickerSearchResult {
            display: symbol.clone(),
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
    reserve_in_usd: Option<String>,
    volume_usd: Option<GeckoSearchVolume>,
}

#[derive(Debug, Deserialize)]
struct GeckoSearchVolume {
    h24: Option<String>,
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

/// Parses GeckoTerminal `/api/v2/search/pools` JSON into deduplicated, allowlisted on-chain
/// [`TickerSearchResult`] entries ranked by 24h volume and liquidity.
#[must_use]
pub fn parse_geckoterminal_search_pools_json(body: &str) -> Vec<TickerSearchResult> {
    let Ok(payload) = serde_json::from_str::<GeckoSearchPayload>(body) else {
        return Vec::new();
    };

    // Deduplicate pools by canonical `{network}:{token_address}`, keeping the pool with highest
    // 24h trading volume (and liquidity as tie-breaker) so multi-pool tokens appear once per chain.
    let mut best_by_symbol: HashMap<String, (f64, f64, TickerSearchResult)> = HashMap::new();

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

        // Hide dead/dust spam pools with zero volume and negligible liquidity.
        if volume_24h <= 0.0 && reserve_usd < 1_000.0 {
            continue;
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

        let canonical = format!("{}:{address}", network.canonical_slug());
        let short_addr = if address.len() > 12 {
            format!("{}…{}", &address[..6], &address[address.len() - 4..])
        } else {
            address.clone()
        };
        let result = TickerSearchResult {
            symbol: canonical.clone(),
            display: display.clone(),
            name: format!("{display} ({short_addr})"),
            asset_kind: SearchAssetKind::OnChain,
            exchange: network.display_name().to_string(),
            liquidity_usd: (reserve_usd > 0.0).then_some(reserve_usd),
        };

        let should_replace =
            best_by_symbol
                .get(&canonical)
                .is_none_or(|(prev_vol, prev_liq, _)| {
                    volume_24h > *prev_vol || (volume_24h == *prev_vol && reserve_usd > *prev_liq)
                });
        if should_replace {
            best_by_symbol.insert(canonical, (volume_24h, reserve_usd, result));
        }
    }

    let mut ranked: Vec<(f64, f64, TickerSearchResult)> = best_by_symbol.into_values().collect();
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.symbol.cmp(&b.2.symbol))
    });
    ranked
        .into_iter()
        .take(MAX_ONCHAIN_RESULTS)
        .map(|(_, _, item)| item)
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

/// Merges Yahoo Finance and GeckoTerminal search hits into a single ranked list.
///
/// Exact ticker matches rise to the top (with on-chain hits prioritized when the query is an
/// explicit `chain:address` or explorer URL), capped at 10 unique symbols.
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

    let mut combined: Vec<TickerSearchResult> = Vec::with_capacity(yahoo.len() + onchain.len());
    if is_onchain_query {
        combined.extend(onchain);
        combined.extend(yahoo);
    } else {
        // Put exact-symbol matches first across both sources (Yahoo exact matches before on-chain),
        // then remaining Yahoo + On-Chain.
        let mut exact = Vec::new();
        let mut rest_yahoo = Vec::new();
        for item in yahoo {
            if is_exact_yahoo_match(&item.display, &query_upper) {
                exact.push(item);
            } else {
                rest_yahoo.push(item);
            }
        }
        let mut rest_onchain = Vec::new();
        for item in onchain {
            if item.display.eq_ignore_ascii_case(&query_upper) {
                exact.push(item);
            } else {
                rest_onchain.push(item);
            }
        }
        combined.extend(exact);
        combined.extend(rest_yahoo);
        combined.extend(rest_onchain);
    }

    let mut seen = HashSet::new();
    combined
        .into_iter()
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
        assert_eq!(parsed[0].asset_kind, SearchAssetKind::Crypto);
        assert_eq!(parsed[1].symbol, "BHYP");
        assert_eq!(parsed[1].asset_kind, SearchAssetKind::Etf);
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
            symbol: "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083".to_string(),
            display: "DRV".to_string(),
            name: "DRV (0x9d0e…d083)".to_string(),
            asset_kind: SearchAssetKind::OnChain,
            exchange: "Base".to_string(),
            liquidity_usd: Some(1_200_000.0),
        }];

        let merged = merge_search_results("BTC", yahoo, onchain);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].symbol, "BTC");
        assert_eq!(merged[1].symbol, "BTC-USD");
        assert_eq!(
            merged[2].symbol,
            "base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"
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
}
