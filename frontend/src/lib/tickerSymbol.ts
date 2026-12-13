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

const ONCHAIN_NETWORK_ALIASES: ReadonlyMap<string, OnChainNetworkSlug> = new Map([
  ['base', 'base'],
  ['eth', 'eth'],
  ['ethereum', 'eth'],
  ['solana', 'solana'],
  ['sol', 'solana'],
  ['arbitrum', 'arbitrum'],
  ['arb', 'arbitrum'],
  ['polygon', 'polygon'],
  ['poly', 'polygon'],
  ['polygon_pos', 'polygon'],
  ['matic', 'polygon'],
  ['bsc', 'bsc'],
  ['bnb', 'bsc'],
  ['robinhood', 'robinhood'],
  ['rh', 'robinhood'],
]);

const TRADITIONAL_TICKER_PATTERN = /^(?:\^[A-Z0-9]|[A-Z0-9])[A-Z0-9.\-^]{0,15}$/;
const EVM_ADDRESS_PATTERN = /^0[xX]([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$/;
const SOLANA_ADDRESS_PATTERN = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const COINGECKO_ID_PATTERN = /^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/;

export const DEFILLAMA_COINGECKO_PREFIX = 'dl:coingecko:';

/**
 * Parses a direct DefiLlama CoinGecko-ID identifier (`dl:coingecko:<id>`, `defillama:coingecko:<id>`,
 * or `coingecko:<id>`), returning `{ coingeckoId, canonical }` or `null` if invalid/not matching.
 */
export function parseDefiLlamaTickerInput(
  raw: string
): { coingeckoId: string; canonical: string } | null {
  const lower = raw.trim().toLowerCase();
  let idPart: string | null = null;
  if (lower.startsWith('dl:coingecko:')) {
    idPart = lower.slice('dl:coingecko:'.length);
  } else if (lower.startsWith('defillama:coingecko:')) {
    idPart = lower.slice('defillama:coingecko:'.length);
  } else if (lower.startsWith('coingecko:')) {
    idPart = lower.slice('coingecko:'.length);
  }
  if (!idPart || !COINGECKO_ID_PATTERN.test(idPart)) return null;
  return { coingeckoId: idPart, canonical: `${DEFILLAMA_COINGECKO_PREFIX}${idPart}` };
}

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
  const network = ONCHAIN_NETWORK_ALIASES.get(rawChain.toLowerCase());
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
  const network = ONCHAIN_NETWORK_ALIASES.get(rawChain);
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
  const dl = parseDefiLlamaTickerInput(raw);
  if (dl) return dl.canonical;
  const parsed = parseOnChainTickerInput(raw);
  if (parsed) return parsed.canonical;
  return raw.trim().toUpperCase();
}

/**
 * Validates either a traditional Yahoo Finance ticker, a direct DefiLlama CoinGecko ID
 * (`dl:coingecko:<id>`), or a supported on-chain asset identifier (including pasted
 * DexScreener/GeckoTerminal URLs).
 */
export function isValidTickerSymbol(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  if (/^https?:\/\//i.test(trimmed) || trimmed.includes(':')) {
    return parseDefiLlamaTickerInput(trimmed) !== null || parseOnChainTickerInput(trimmed) !== null;
  }
  const upper = trimmed.toUpperCase();
  if (upper === '.' || upper.includes('..') || upper.startsWith('IDX-')) return false;
  return TRADITIONAL_TICKER_PATTERN.test(upper);
}

/**
 * Smart `onChange` formatter for ticker text inputs:
 * - Pasting a DexScreener/GeckoTerminal URL, full `chain:address`, or `dl:coingecko:<id>` normalizes it.
 * - While typing a URL (`http...`) or colon-prefixed identifier (`chain:...`, `dl:...`),
 *   preserves exact casing without forcing uppercase.
 * - While typing standard tickers (`spy`, `btc-usd`), uppercases cleanly as before.
 */
export function normalizeTickerInputOnChange(raw: string): string {
  const dl = parseDefiLlamaTickerInput(raw);
  if (dl) return dl.canonical;
  const parsed = parseOnChainTickerInput(raw);
  if (parsed) return parsed.canonical;
  const trimmedStart = raw.trimStart();
  if (/^https?:/i.test(trimmedStart) || trimmedStart.includes(':')) {
    return raw.replace(/\s+/g, '');
  }
  return raw.toUpperCase();
}

const MAX_REMEMBERED_DISPLAY_LABELS = 128;
const DISPLAY_LABELS_STORAGE_KEY = 'portfolio-backtester:ticker-labels:v1';
const rememberedDisplayLabels = new Map<string, string>();
const displayLabelListeners = new Set<() => void>();
let displayLabelsHydrated = false;
let displayLabelsVersion = 0;

function notifyDisplayLabelListeners(): void {
  displayLabelsVersion += 1;
  for (const listener of displayLabelListeners) {
    listener();
  }
}

/** Subscribes to changes in remembered on-chain ticker display labels (for `useSyncExternalStore`). */
export function subscribeTickerDisplayLabels(listener: () => void): () => void {
  displayLabelListeners.add(listener);
  return () => {
    displayLabelListeners.delete(listener);
  };
}

/** Monotonic snapshot counter for `useSyncExternalStore` subscribers. */
export function getTickerDisplayLabelsVersion(): number {
  hydrateDisplayLabelsFromStorage();
  return displayLabelsVersion;
}

function readLabelStorage(): Storage | null {
  try {
    return typeof window !== 'undefined' ? window.localStorage : null;
  } catch {
    return null;
  }
}

function hydrateDisplayLabelsFromStorage(): void {
  if (displayLabelsHydrated) return;
  displayLabelsHydrated = true;
  const storage = readLabelStorage();
  if (!storage) return;
  try {
    const raw = storage.getItem(DISPLAY_LABELS_STORAGE_KEY);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return;
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof v === 'string' && v.trim().length > 0 && v.trim().length <= 24) {
        const canonical = normalizeTickerSymbol(k);
        if (canonical) rememberedDisplayLabels.set(canonical, v.trim());
      }
      if (rememberedDisplayLabels.size >= MAX_REMEMBERED_DISPLAY_LABELS) break;
    }
  } catch {
    // Ignore corrupt or restricted storage entries
  }
}

function persistDisplayLabelsToStorage(): void {
  const storage = readLabelStorage();
  if (!storage) return;
  try {
    const obj: Record<string, string> = {};
    for (const [k, v] of rememberedDisplayLabels.entries()) {
      obj[k] = v;
    }
    storage.setItem(DISPLAY_LABELS_STORAGE_KEY, JSON.stringify(obj));
  } catch {
    // Ignore quota or privacy-mode storage errors
  }
}

function extractCoverageShortName(coverageName: string | null | undefined): string | null {
  if (!coverageName) return null;
  const trimmed = coverageName.trim();
  const parenIdx = trimmed.lastIndexOf(' (');
  const shortName = (parenIdx > 0 ? trimmed.slice(0, parenIdx) : trimmed).trim();
  return shortName.length > 0 && shortName.length <= 24 ? shortName : null;
}

/**
 * Remembers a clean human-readable display ticker (e.g. `"DRV"`, `"AERO"`) for a canonical symbol
 * (e.g. `"base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083"`) and persists it in `localStorage` so
 * inputs, portfolio cards, and allocation previews show clean symbols even after a page reload.
 */
export function rememberTickerDisplayLabel(symbol: string, display: string): void {
  hydrateDisplayLabelsFromStorage();
  const canonical = normalizeTickerSymbol(symbol);
  const cleanDisplay = display.trim();
  if (!canonical || !cleanDisplay) return;
  const previous = rememberedDisplayLabels.get(canonical);
  if (rememberedDisplayLabels.has(canonical)) {
    rememberedDisplayLabels.delete(canonical);
  } else if (rememberedDisplayLabels.size >= MAX_REMEMBERED_DISPLAY_LABELS) {
    const oldest = rememberedDisplayLabels.keys().next().value;
    if (oldest !== undefined) rememberedDisplayLabels.delete(oldest);
  }
  rememberedDisplayLabels.set(canonical, cleanDisplay);
  if (previous !== cleanDisplay) {
    persistDisplayLabelsToStorage();
    notifyDisplayLabelListeners();
  }
}

export function hasRememberedTickerDisplayLabel(symbol: string): boolean {
  hydrateDisplayLabelsFromStorage();
  const canonical = normalizeTickerSymbol(symbol);
  return Boolean(canonical && rememberedDisplayLabels.has(canonical));
}

export function rememberTickerDisplayLabelsFromCoverage(
  coverage: readonly { ticker: string; name?: string | null }[] | undefined
): void {
  if (!coverage || coverage.length === 0) return;
  hydrateDisplayLabelsFromStorage();
  let changed = false;
  for (const item of coverage) {
    const parsed = parseOnChainTickerInput(item.ticker);
    if (!parsed) continue;
    const shortName = extractCoverageShortName(item.name);
    if (!shortName) continue;
    const previous = rememberedDisplayLabels.get(parsed.canonical);
    if (rememberedDisplayLabels.has(parsed.canonical)) {
      rememberedDisplayLabels.delete(parsed.canonical);
    } else if (rememberedDisplayLabels.size >= MAX_REMEMBERED_DISPLAY_LABELS) {
      const oldest = rememberedDisplayLabels.keys().next().value;
      if (oldest !== undefined) rememberedDisplayLabels.delete(oldest);
    }
    rememberedDisplayLabels.set(parsed.canonical, shortName);
    if (previous !== shortName) {
      changed = true;
    }
  }
  if (changed) {
    persistDisplayLabelsToStorage();
    notifyDisplayLabelListeners();
  }
}

export function clearRememberedTickerDisplayLabels(): void {
  const hadEntries = rememberedDisplayLabels.size > 0;
  rememberedDisplayLabels.clear();
  displayLabelsHydrated = true;
  const storage = readLabelStorage();
  try {
    storage?.removeItem(DISPLAY_LABELS_STORAGE_KEY);
  } catch {
    // Ignore storage cleanup errors
  }
  if (hadEntries) {
    notifyDisplayLabelListeners();
  }
}

/**
 * Strips Yahoo Finance's `-USD` currency pair suffix and 4+ digit CoinMarketCap numeric IDs
 * (`BTC-USD` -> `BTC`, `HYPE32196-USD` -> `HYPE`, `DRV35014-USD` -> `DRV`), while preserving
 * short numeric tickers like `1INCH-USD` -> `1INCH` and `C98-USD` -> `C98`.
 */
function stripYahooCryptoSuffix(ticker: string): string {
  const match = /^([A-Za-z0-9]*[A-Za-z][A-Za-z0-9]*?)(?:\d{4,})?-USD$/i.exec(ticker.trim());
  if (!match) return ticker;
  return match[1].toUpperCase();
}

/**
 * Formats a ticker for compact UI badges, pills, and autocomplete inputs.
 *
 * - Traditional tickers render as-is (`SPY`, `BRK.B`).
 * - Yahoo crypto tickers strip `-USD` and 4+ digit CMC IDs (`BTC-USD` -> `BTC`, `HYPE32196-USD` -> `HYPE`).
 * - On-chain assets render using `coverageName`, a remembered autocomplete label (`DRV`, `AERO`),
 *   or a shortened `chain:0x1234…abcd` fallback before metadata loads.
 */
export function formatTickerDisplay(ticker: string, coverageName?: string | null): string {
  const dl = parseDefiLlamaTickerInput(ticker);
  if (dl) return `DefiLlama:${dl.coingeckoId}`;
  const parsed = parseOnChainTickerInput(ticker);
  if (!parsed) return stripYahooCryptoSuffix(ticker);

  const shortName = extractCoverageShortName(coverageName);
  if (shortName) return shortName;

  hydrateDisplayLabelsFromStorage();
  const remembered = rememberedDisplayLabels.get(parsed.canonical);
  if (remembered) return remembered;

  const { network, address } = parsed;
  if (address.length > 12) {
    return `${network}:${address.slice(0, 6)}…${address.slice(-4)}`;
  }
  return parsed.canonical;
}
