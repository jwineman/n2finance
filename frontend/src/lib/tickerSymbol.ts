/**
 * Pure ticker & on-chain crypto identifier parsing, validation, and display formatting.
 *
 * Mirrors `core/src/onchain.rs` + `core/src/yahoo_parse.rs` so traditional tickers (`SPY`,
 * `BTC-USD`, `^IRX`), canonical `{network}:{address}` identifiers (`base:0x...`, `solana:...`,
 * `robinhood:0x...`), and pasted DexScreener/GeckoTerminal URLs normalize identically on client
 * and server.
 */

export type OnChainNetworkSlug =
  | 'base'
  | 'eth'
  | 'solana'
  | 'arbitrum'
  | 'polygon'
  | 'bsc'
  | 'robinhood';

const ONCHAIN_NETWORK_ALIASES: Record<string, OnChainNetworkSlug> = {
  base: 'base',
  eth: 'eth',
  ethereum: 'eth',
  solana: 'solana',
  sol: 'solana',
  arbitrum: 'arbitrum',
  arb: 'arbitrum',
  polygon: 'polygon',
  poly: 'polygon',
  polygon_pos: 'polygon',
  matic: 'polygon',
  bsc: 'bsc',
  bnb: 'bsc',
  robinhood: 'robinhood',
  rh: 'robinhood',
};

const TRADITIONAL_TICKER_PATTERN = /^(?:\^[A-Z0-9]|[A-Z0-9])[A-Z0-9.\-^]{0,15}$/;
const EVM_ADDRESS_PATTERN = /^0[xX]([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$/;
const SOLANA_ADDRESS_PATTERN = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;

export interface ParsedOnChainAsset {
  network: OnChainNetworkSlug;
  address: string;
  canonical: string;
}

function normalizeChainAddress(network: OnChainNetworkSlug, rawAddress: string): string | null {
  const trimmed = rawAddress.trim();
  if (network === 'solana') {
    return SOLANA_ADDRESS_PATTERN.test(trimmed) ? trimmed : null;
  }
  if (!EVM_ADDRESS_PATTERN.test(trimmed)) return null;
  return `0x${trimmed.slice(2).toLowerCase()}`;
}

function parseExplorerUrl(trimmed: string): ParsedOnChainAsset | null {
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
  const host = url.hostname.toLowerCase();
  const segments = url.pathname.split('/').filter(Boolean);

  let rawChain: string | undefined;
  let rawAddr: string | undefined;
  if (host === 'dexscreener.com' || host === 'www.dexscreener.com') {
    [rawChain, rawAddr] = segments;
  } else if (host === 'geckoterminal.com' || host === 'www.geckoterminal.com') {
    const [chain, kind, addr] = segments;
    if (kind && (kind.toLowerCase() === 'pools' || kind.toLowerCase() === 'tokens')) {
      rawChain = chain;
      rawAddr = addr;
    }
  } else {
    return null;
  }

  if (!rawChain || !rawAddr) return null;
  const network = ONCHAIN_NETWORK_ALIASES[rawChain.toLowerCase()];
  if (!network) return null;
  const address = normalizeChainAddress(network, rawAddr);
  if (!address) return null;
  return { network, address, canonical: `${network}:${address}` };
}

/**
 * Parses an explicit `chain:address` string or a pasted DexScreener/GeckoTerminal URL.
 * Returns `null` if the string is not a valid on-chain identifier.
 */
export function parseOnChainTickerInput(raw: string): ParsedOnChainAsset | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  if (/^https?:\/\//i.test(trimmed)) {
    return parseExplorerUrl(trimmed);
  }

  const colonIdx = trimmed.indexOf(':');
  if (colonIdx <= 0) return null;
  const rawChain = trimmed.slice(0, colonIdx).trim().toLowerCase();
  const rawAddr = trimmed.slice(colonIdx + 1);
  const network = ONCHAIN_NETWORK_ALIASES[rawChain];
  if (!network) return null;
  const address = normalizeChainAddress(network, rawAddr);
  if (!address) return null;
  return { network, address, canonical: `${network}:${address}` };
}

export function isOnChainTickerSymbol(raw: string): boolean {
  return parseOnChainTickerInput(raw) !== null;
}

/**
 * Normalizes a ticker symbol or on-chain input to its canonical representation:
 * - Valid `chain:address` or DexScreener/GeckoTerminal URL -> canonical `{network}:{address}`
 *   (lowercase hex for EVM, case-preserving Base58 for Solana)
 * - Traditional symbols -> trimmed uppercase (`SPY`, `BTC-USD`, `^IRX`)
 */
export function normalizeTickerSymbol(raw: string): string {
  const parsed = parseOnChainTickerInput(raw);
  if (parsed) return parsed.canonical;
  return raw.trim().toUpperCase();
}

/**
 * Validates either a traditional Yahoo Finance ticker or a supported on-chain asset identifier
 * (including pasted DexScreener/GeckoTerminal URLs).
 */
export function isValidTickerSymbol(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  if (/^https?:\/\//i.test(trimmed) || trimmed.includes(':')) {
    return parseOnChainTickerInput(trimmed) !== null;
  }
  const upper = trimmed.toUpperCase();
  if (upper === '.' || upper.includes('..') || upper.startsWith('IDX-')) return false;
  return TRADITIONAL_TICKER_PATTERN.test(upper);
}

/**
 * Smart `onChange` formatter for ticker text inputs:
 * - Pasting a DexScreener/GeckoTerminal URL or full `chain:address` immediately normalizes it.
 * - While typing a URL (`http...`) or `chain:...` (including case-sensitive Solana addresses),
 *   preserves exact casing without forcing uppercase.
 * - While typing standard tickers (`spy`, `btc-usd`), uppercases cleanly as before.
 */
export function normalizeTickerInputOnChange(raw: string): string {
  const parsed = parseOnChainTickerInput(raw);
  if (parsed) return parsed.canonical;
  const trimmedStart = raw.trimStart();
  if (/^https?:/i.test(trimmedStart) || trimmedStart.includes(':')) {
    return raw.replace(/\s+/g, '');
  }
  return raw.toUpperCase();
}

/**
 * Formats a ticker for compact UI badges/pills.
 *
 * Standard tickers render as-is (`SPY`, `BTC-USD`). On-chain assets render using their short
 * token symbol from `coverageName` (e.g. `"BLOCKTRONICS"` from `"BLOCKTRONICS (Base)"`), falling
 * back to a shortened `chain:0x1234…abcd` form before metadata loads.
 */
export function formatTickerDisplay(ticker: string, coverageName?: string | null): string {
  const parsed = parseOnChainTickerInput(ticker);
  if (!parsed) return ticker;

  if (coverageName) {
    const trimmed = coverageName.trim();
    const parenIdx = trimmed.lastIndexOf(' (');
    const shortName = (parenIdx > 0 ? trimmed.slice(0, parenIdx) : trimmed).trim();
    if (shortName.length > 0 && shortName.length <= 24) {
      return shortName;
    }
  }

  const { network, address } = parsed;
  if (address.length > 12) {
    return `${network}:${address.slice(0, 6)}…${address.slice(-4)}`;
  }
  return parsed.canonical;
}
