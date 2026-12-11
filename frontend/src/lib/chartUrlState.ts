import { deflateSync, Inflate } from 'fflate';
import type {
  AllocationInput,
  BacktestResponse,
  Portfolio,
  PortfolioSlice,
  RiskFreeRate,
  Strategy,
} from '../types';
import { backtestKey, type Backtest } from './portfolioStore';
import {
  computePortfolioLeafAllocations,
  isValidStrategy,
} from './strategyStore';

export type ChartScale = 'linear' | 'log';
export type AppPage = 'backtest' | 'portfolios' | 'strategies';
export type BacktestTab = 'chart' | 'data';

export function parsePageFromPathname(pathname: string): AppPage {
  const normalized = pathname.replace(/\/+$/, '').toLowerCase();
  if (normalized === '/portfolios') return 'portfolios';
  if (normalized === '/strategies') return 'strategies';
  return 'backtest';
}

export function pathForPage(page: AppPage): string {
  switch (page) {
    case 'portfolios':
      return '/portfolios';
    case 'strategies':
      return '/strategies';
    case 'backtest':
      return '/backtest';
  }
}

export function parseBacktestTabFromPathname(pathname: string): BacktestTab {
  const normalized = pathname.replace(/\/+$/, '').toLowerCase();
  return normalized === '/backtest/data' ? 'data' : 'chart';
}

export function pathForBacktestTab(tab: BacktestTab): string {
  return tab === 'data' ? '/backtest/data' : '/backtest/chart';
}

export const GRAPH_BENCHMARK_SERIES = [
  { key: 'VT', label: 'Global Stock Market' },
  { key: 'AOR', label: 'AOR (60/40)' },
  { key: 'SPY', label: 'S&P 500' },
  { key: 'QQQ', label: 'Nasdaq' },
] as const;

export type BenchmarkSeriesKey = (typeof GRAPH_BENCHMARK_SERIES)[number]['key'];

export const ALL_KNOWN_SERIES = [
  'portfolio',
  ...GRAPH_BENCHMARK_SERIES.map((series) => series.key),
] as const;

export const DEFAULT_BENCHMARK_TICKER = 'VT';

export const DEFAULT_VISIBLE_SERIES: readonly string[] = [DEFAULT_BENCHMARK_TICKER];

const CUSTOM_TOKEN_PREFIX = 'c:';
const MAX_SHARED_PORTFOLIOS = 8;
const MAX_CUSTOM_TOKEN_CHARS = 8192;
const MAX_COMPRESSED_TOKEN_CHARS = 16384;
const MAX_DECOMPRESSED_SHARE_BYTES = 32768;
const MAX_SHARED_NESTING_DEPTH = 8;
const TICKER_PATTERN = /^(?:\^[A-Z0-9]|[A-Z0-9])[A-Z0-9.\-^]{0,15}$/;
const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

export function isValidTickerSymbol(raw: string): boolean {
  return TICKER_PATTERN.test(raw.trim().toUpperCase());
}

export interface UrlPortfolio {
  name: string;
  allocations: AllocationInput[];
  slices?: PortfolioSlice[];
  native_strategies?: Strategy[];
  rebalance_threshold_pct?: number | null;
  initial_capital: number;
  risk_free_rate: RiskFreeRate;
  align_to_benchmarks: boolean;
  start_date: string | null;
  end_date: string | null;
  portfolio?: Portfolio;
  /** Explicit user-added overlay strategies when encoded from a Backtest object. */
  overlay_strategies?: Strategy[];
  /** Benchmark ticker associated with this backtest (defaults to `'VT'` when omitted). */
  benchmark_ticker?: string;
}

interface CompactCustomPortfolioPayload {
  n: string;
  a?: Array<[string, number]>;
  r?: number | null;
  c?: number;
  f?: number;
  w?: boolean;
  s?: string;
  e?: string;
  p?: Portfolio;
  /** Native built-in portfolio strategies for flat portfolios (compact v1 format). */
  ns?: Strategy[];
  o?: Strategy[];
  /** Benchmark ticker for this backtest when different from `'VT'`. */
  bm?: string;
}

interface CompressedShareEnvelope {
  v: 1;
  b?: string[];
  c?: CompactCustomPortfolioPayload[];
  l?: boolean;
  t?: boolean;
  s?: string;
  e?: string;
  /** Explicitly selected series: built-in benchmark ticker or 0-based index into `c`. */
  sel?: string | number;
}

export type SelectedUrlSeries =
  | { kind: 'benchmark'; ticker: string }
  | { kind: 'custom'; index: number };

export interface ChartUrlState {
  hasSeriesParam: boolean;
  hidden: Record<string, boolean>;
  /** First active benchmark ticker on the chart (defaults to `'VT'` when no URL series param is given, or `null` when omitted). */
  benchmarkTicker: string | null;
  /** All deduplicated active benchmark tickers parsed from the URL (defaults to `['VT']` when no URL series param is given). */
  benchmarkTickers: string[];
  portfolios: UrlPortfolio[];
  scale: ChartScale;
  showRebalances: boolean;
  startDate: string | null;
  endDate: string | null;
  selectedSeries: SelectedUrlSeries | null;
}

function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

function base64UrlToBytes(encoded: string): Uint8Array | null {
  if (!/^[A-Za-z0-9_-]+$/.test(encoded)) return null;
  const padded = encoded.replace(/-/g, '+').replace(/_/g, '/');
  const padLen = (4 - (padded.length % 4)) % 4;
  try {
    const binary = atob(padded + '='.repeat(padLen));
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  } catch {
    return null;
  }
}

function toBase64Url(text: string): string {
  return bytesToBase64Url(new TextEncoder().encode(text));
}

function fromBase64Url(encoded: string): string | null {
  const bytes = base64UrlToBytes(encoded);
  if (!bytes) return null;
  try {
    return new TextDecoder().decode(bytes);
  } catch {
    return null;
  }
}

function flattenSpecAllocations(spec: Portfolio): AllocationInput[] {
  const weights = new Map<string, number>();
  const walk = (node: Portfolio, scale: number) => {
    for (const slice of node.slices) {
      const eff = scale * (slice.weight / 100);
      if (slice.kind === 'ticker') {
        const sym = slice.symbol.trim().toUpperCase();
        weights.set(sym, (weights.get(sym) ?? 0) + eff * 100);
      } else {
        walk(slice.portfolio, eff);
      }
    }
  };
  walk(spec, 1);
  return Array.from(weights.entries()).map(([ticker, weight]) => ({
    ticker,
    weight: Math.round(weight * 10_000) / 10_000,
  }));
}

function hasNestedSubPortfolio(spec: Portfolio | undefined): boolean {
  return spec?.slices.some((s) => s.kind === 'portfolio') ?? false;
}

function sanitizePortfolioName(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  // Strip ASCII control characters and cap length to match the builder input limit
  const cleaned = [...raw.trim()]
    .filter((ch) => {
      const code = ch.charCodeAt(0);
      return code >= 0x20 && code !== 0x7f;
    })
    .join('')
    .slice(0, 48)
    .trim();
  return cleaned.length > 0 ? cleaned : null;
}

function sanitizePortfolioSpec(raw: unknown, depth = 0): Portfolio | null {
  if (depth > MAX_SHARED_NESTING_DEPTH || !raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const name = sanitizePortfolioName(obj.name);
  if (!name) return null;

  if (!Array.isArray(obj.slices) || obj.slices.length === 0 || obj.slices.length > 20) return null;
  const slices: PortfolioSlice[] = [];
  let weightSum = 0;
  for (const rawSlice of obj.slices) {
    if (!rawSlice || typeof rawSlice !== 'object') return null;
    const s = rawSlice as Record<string, unknown>;
    if (typeof s.weight !== 'number' || !Number.isFinite(s.weight) || s.weight <= 0 || s.weight > 100) {
      return null;
    }
    weightSum += s.weight;
    if (s.kind === 'ticker') {
      if (typeof s.symbol !== 'string') return null;
      const symbol = s.symbol.trim().toUpperCase();
      if (!TICKER_PATTERN.test(symbol) || symbol === '.' || symbol.includes('..')) return null;
      slices.push({ kind: 'ticker', symbol, weight: s.weight });
    } else if (s.kind === 'portfolio') {
      const child = sanitizePortfolioSpec(s.portfolio, depth + 1);
      if (!child) return null;
      slices.push({ kind: 'portfolio', portfolio: child, weight: s.weight });
    } else {
      return null;
    }
  }
  if (Math.abs(weightSum - 100) > 0.1) return null;

  let legacyDriftThreshold: number | null = null;
  if (obj.rebalance !== undefined) {
    if (!obj.rebalance || typeof obj.rebalance !== 'object') return null;
    const reb = obj.rebalance as Record<string, unknown>;
    if (reb.kind === 'buy_and_hold') {
      legacyDriftThreshold = null;
    } else if (
      reb.kind === 'drift_band' &&
      typeof reb.threshold_pct === 'number' &&
      Number.isFinite(reb.threshold_pct) &&
      reb.threshold_pct >= 0.1 &&
      reb.threshold_pct < 100
    ) {
      legacyDriftThreshold = reb.threshold_pct;
    } else {
      return null;
    }
  }

  let strategies: Strategy[] | undefined;
  if (obj.strategies !== undefined) {
    if (!Array.isArray(obj.strategies) || obj.strategies.length > 10) return null;
    const valid: Strategy[] = [];
    for (const rawStrat of obj.strategies) {
      if (!isValidStrategy(rawStrat)) return null;
      valid.push(rawStrat);
    }
    if (valid.length > 0) {
      strategies = valid;
    }
  }

  if (legacyDriftThreshold !== null) {
    const existing = strategies ?? [];
    const hasRebalanceStrategy = existing.some(
      (s) => s.kind === 'drift_band_rebalance' || s.kind === 'time_based_rebalance'
    );
    if (!hasRebalanceStrategy) {
      strategies = [
        ...existing,
        {
          kind: 'drift_band_rebalance',
          name: `Drift Band ±${legacyDriftThreshold}%`,
          threshold_pct: legacyDriftThreshold,
        },
      ];
    }
  }

  return {
    name,
    slices,
    ...(strategies ? { strategies } : {}),
  };
}

export function encodeCustomPortfolioParam(portfolio: UrlPortfolio): string {
  const leafAllocations =
    portfolio.slices && portfolio.slices.length > 0
      ? computePortfolioLeafAllocations({ slices: portfolio.slices })
      : portfolio.allocations;
  const payload: CompactCustomPortfolioPayload = {
    n: portfolio.name.trim().slice(0, 48),
    a: leafAllocations.map((a) => [a.ticker.trim().toUpperCase(), a.weight]),
    r: portfolio.rebalance_threshold_pct ?? null,
  };
  if (portfolio.initial_capital !== 10000) {
    payload.c = portfolio.initial_capital;
  }
  if (portfolio.risk_free_rate.kind === 'fixed') {
    payload.f = portfolio.risk_free_rate.rate_pct;
  }
  if (!portfolio.align_to_benchmarks) {
    payload.w = false;
  }
  if (portfolio.start_date) {
    payload.s = portfolio.start_date;
  }
  if (portfolio.end_date) {
    payload.e = portfolio.end_date;
  }
  if (portfolio.portfolio) {
    payload.p = portfolio.portfolio;
  } else {
    const slices = portfolio.slices;
    const hasNested = slices?.some((s) => s.kind === 'portfolio') ?? false;
    const nativeStrategies = portfolio.native_strategies ?? [];
    const hasNative = nativeStrategies.length > 0;
    if (hasNested || hasNative) {
      const resolvedSlices: PortfolioSlice[] =
        slices && slices.length > 0
          ? slices
          : portfolio.allocations.map((a) => ({
              kind: 'ticker',
              symbol: a.ticker.trim().toUpperCase(),
              weight: a.weight,
            }));
      payload.p = {
        name: portfolio.name,
        slices: resolvedSlices,
        ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
      };
    }
  }
  if (portfolio.overlay_strategies !== undefined) {
    payload.o = portfolio.overlay_strategies;
  }
  return `${CUSTOM_TOKEN_PREFIX}${toBase64Url(JSON.stringify(payload))}`;
}

export function encodeBacktestParam(backtest: Backtest): string {
  const { portfolio } = backtest;
  const nativeStrategies = portfolio.strategies ?? [];
  const hasNested = portfolio.slices.some((s) => s.kind === 'portfolio');
  const overlayStrategies = backtest.overlay_strategies;
  const needsSpec = hasNested || nativeStrategies.length > 0 || overlayStrategies.length > 0;

  return encodeCustomPortfolioParam({
    name: portfolio.name,
    allocations: computePortfolioLeafAllocations(portfolio),
    rebalance_threshold_pct: null,
    initial_capital: backtest.initial_capital,
    risk_free_rate: backtest.risk_free_rate,
    align_to_benchmarks: backtest.align_to_benchmarks,
    start_date: backtest.start_date,
    end_date: backtest.end_date,
    ...(needsSpec ? { portfolio } : {}),
    ...(nativeStrategies.length > 0 || overlayStrategies.length > 0
      ? { overlay_strategies: overlayStrategies }
      : {}),
  });
}

function buildCompactV1FromUrlPortfolio(
  portfolio: UrlPortfolio
): CompactCustomPortfolioPayload {
  const payload: CompactCustomPortfolioPayload = {
    n: portfolio.name.trim().slice(0, 48),
  };

  let resolvedSpec: Portfolio | undefined = portfolio.portfolio;
  if (!resolvedSpec) {
    const slices = portfolio.slices;
    const hasNested = slices?.some((s) => s.kind === 'portfolio') ?? false;
    const nativeStrategies = portfolio.native_strategies ?? [];
    const hasNative = nativeStrategies.length > 0;
    if (hasNested || hasNative) {
      const resolvedSlices: PortfolioSlice[] =
        slices && slices.length > 0
          ? slices
          : portfolio.allocations.map((a) => ({
              kind: 'ticker',
              symbol: a.ticker.trim().toUpperCase(),
              weight: a.weight,
            }));
      resolvedSpec = {
        name: portfolio.name,
        slices: resolvedSlices,
        ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
      };
    }
  }

  if (resolvedSpec && hasNestedSubPortfolio(resolvedSpec)) {
    // Nested portfolio: emit `p` only (omit duplicate flat `a`)
    payload.p = resolvedSpec;
  } else {
    // Flat portfolio: emit compact `a` + optional `ns` (omit verbose `p.slices`)
    const leafAllocations =
      portfolio.slices && portfolio.slices.length > 0
        ? computePortfolioLeafAllocations({ slices: portfolio.slices })
        : portfolio.allocations;
    payload.a = leafAllocations.map((a) => [a.ticker.trim().toUpperCase(), a.weight]);
    const nativeStrategies = resolvedSpec?.strategies ?? [];
    if (nativeStrategies.length > 0) {
      payload.ns = nativeStrategies;
    }
  }

  const hasExplicitRebalanceStrategy =
    (portfolio.overlay_strategies ?? []).some(
      (s) => s.kind === 'drift_band_rebalance' || s.kind === 'time_based_rebalance'
    ) ||
    (payload.ns ?? []).some(
      (s) => s.kind === 'drift_band_rebalance' || s.kind === 'time_based_rebalance'
    );
  if (!hasExplicitRebalanceStrategy && portfolio.rebalance_threshold_pct != null) {
    payload.r = portfolio.rebalance_threshold_pct;
  }
  if (portfolio.initial_capital !== 10000) {
    payload.c = portfolio.initial_capital;
  }
  if (portfolio.risk_free_rate.kind === 'fixed') {
    payload.f = portfolio.risk_free_rate.rate_pct;
  }
  if (!portfolio.align_to_benchmarks) {
    payload.w = false;
  }
  if (portfolio.start_date) {
    payload.s = portfolio.start_date;
  }
  if (portfolio.end_date) {
    payload.e = portfolio.end_date;
  }
  if (portfolio.overlay_strategies && portfolio.overlay_strategies.length > 0) {
    payload.o = portfolio.overlay_strategies;
  }
  const cleanBench = portfolio.benchmark_ticker?.trim().toUpperCase();
  if (cleanBench && cleanBench !== DEFAULT_BENCHMARK_TICKER && isValidTickerSymbol(cleanBench)) {
    payload.bm = cleanBench;
  }

  return payload;
}

function buildCompactV1FromBacktest(backtest: Backtest): CompactCustomPortfolioPayload {
  const { portfolio } = backtest;
  const nativeStrategies = portfolio.strategies ?? [];
  const hasNested = portfolio.slices.some((s) => s.kind === 'portfolio');
  const overlayStrategies = backtest.overlay_strategies;
  const needsSpec = hasNested || nativeStrategies.length > 0;
  const cleanBench = backtest.benchmark_ticker?.trim().toUpperCase();

  return buildCompactV1FromUrlPortfolio({
    name: portfolio.name,
    allocations: computePortfolioLeafAllocations(portfolio),
    rebalance_threshold_pct: null,
    initial_capital: backtest.initial_capital,
    risk_free_rate: backtest.risk_free_rate,
    align_to_benchmarks: backtest.align_to_benchmarks,
    start_date: backtest.start_date,
    end_date: backtest.end_date,
    ...(needsSpec ? { portfolio } : {}),
    ...(overlayStrategies.length > 0 ? { overlay_strategies: overlayStrategies } : {}),
    ...(cleanBench && cleanBench !== DEFAULT_BENCHMARK_TICKER
      ? { benchmark_ticker: cleanBench }
      : {}),
  });
}

function decodeCompactPayloadObject(
  parsed: unknown,
  isV1Compact: boolean
): UrlPortfolio | null {
  if (!parsed || typeof parsed !== 'object') return null;
  const obj = parsed as Record<string, unknown>;

  const name = sanitizePortfolioName(obj.n);
  if (!name) return null;

  const portfolioSpecRaw = obj.p === undefined ? undefined : sanitizePortfolioSpec(obj.p);
  if (obj.p !== undefined && portfolioSpecRaw === null) return null;

  let allocations: AllocationInput[];
  if (obj.a !== undefined) {
    if (!Array.isArray(obj.a) || obj.a.length === 0 || obj.a.length > 20) return null;
    allocations = [];
    const seenTickers = new Set<string>();
    let totalWeight = 0;

    for (const entry of obj.a) {
      if (!Array.isArray(entry) || entry.length !== 2) return null;
      const [rawTicker, rawWeight] = entry;
      if (typeof rawTicker !== 'string' || typeof rawWeight !== 'number') return null;
      const ticker = rawTicker.trim().toUpperCase();
      if (
        !TICKER_PATTERN.test(ticker) ||
        ticker === '.' ||
        ticker.includes('..') ||
        seenTickers.has(ticker)
      ) {
        return null;
      }
      if (!Number.isFinite(rawWeight) || rawWeight <= 0 || rawWeight > 100) return null;
      seenTickers.add(ticker);
      totalWeight += rawWeight;
      allocations.push({ ticker, weight: rawWeight });
    }
    if (Math.abs(totalWeight - 100) > 0.1) return null;
  } else if (isV1Compact && portfolioSpecRaw) {
    allocations = flattenSpecAllocations(portfolioSpecRaw);
    if (allocations.length === 0) return null;
  } else {
    return null;
  }

  let nativeStrategies: Strategy[] | undefined;
  if (obj.ns !== undefined) {
    if (!Array.isArray(obj.ns) || obj.ns.length > 10) return null;
    const validNative: Strategy[] = [];
    for (const rawStrat of obj.ns) {
      if (!isValidStrategy(rawStrat)) return null;
      validNative.push(rawStrat);
    }
    if (validNative.length > 0) {
      nativeStrategies = validNative;
    }
  }

  const rawRebal = obj.r;
  let rebalanceThresholdPct: number | null;
  if (rawRebal === null || (isV1Compact && rawRebal === undefined)) {
    rebalanceThresholdPct = null;
  } else if (
    typeof rawRebal === 'number' &&
    Number.isFinite(rawRebal) &&
    rawRebal >= 0.1 &&
    rawRebal <= 100
  ) {
    rebalanceThresholdPct = rawRebal;
  } else {
    return null;
  }

  const initialCapital =
    obj.c === undefined
      ? 10000
      : typeof obj.c === 'number' && Number.isFinite(obj.c) && obj.c >= 1 && obj.c <= 1e12
        ? obj.c
        : null;
  if (initialCapital === null) return null;

  let riskFreeRate: RiskFreeRate;
  if (obj.f === undefined) {
    riskFreeRate = { kind: 'historical' };
  } else if (
    typeof obj.f === 'number' &&
    Number.isFinite(obj.f) &&
    obj.f >= -20 &&
    obj.f <= 50
  ) {
    riskFreeRate = { kind: 'fixed', rate_pct: obj.f };
  } else {
    return null;
  }

  const alignToBenchmarks =
    obj.w === undefined ? true : typeof obj.w === 'boolean' ? obj.w : null;
  if (alignToBenchmarks === null) return null;

  const startDate =
    obj.s === undefined
      ? null
      : typeof obj.s === 'string' && ISO_DATE_PATTERN.test(obj.s)
        ? obj.s
        : null;
  if (obj.s !== undefined && startDate === null) return null;

  const endDate =
    obj.e === undefined
      ? null
      : typeof obj.e === 'string' && ISO_DATE_PATTERN.test(obj.e)
        ? obj.e
        : null;
  if (obj.e !== undefined && endDate === null) return null;

  let overlayStrategies: Strategy[] | undefined;
  if (obj.o !== undefined) {
    if (!Array.isArray(obj.o) || obj.o.length > 10) return null;
    const validOverlays: Strategy[] = [];
    for (const rawStrat of obj.o) {
      if (!isValidStrategy(rawStrat)) return null;
      validOverlays.push(rawStrat);
    }
    overlayStrategies = validOverlays;
  } else if (isV1Compact) {
    overlayStrategies = [];
  }

  let portfolioSpec: Portfolio | undefined = portfolioSpecRaw ?? undefined;
  if (!portfolioSpec && isV1Compact && nativeStrategies && nativeStrategies.length > 0) {
    portfolioSpec = {
      name,
      slices: allocations.map((a) => ({ kind: 'ticker', symbol: a.ticker, weight: a.weight })),
      strategies: nativeStrategies,
    };
  }

  let benchmarkTicker: string | undefined;
  if (typeof obj.bm === 'string') {
    const cleanBm = obj.bm.trim().toUpperCase();
    if (cleanBm && cleanBm !== 'PORTFOLIO' && TICKER_PATTERN.test(cleanBm)) {
      benchmarkTicker = cleanBm;
    }
  }

  return {
    name,
    allocations,
    rebalance_threshold_pct: rebalanceThresholdPct,
    initial_capital: initialCapital,
    risk_free_rate: riskFreeRate,
    align_to_benchmarks: alignToBenchmarks,
    start_date: startDate,
    end_date: endDate,
    ...(portfolioSpec ? { portfolio: portfolioSpec } : {}),
    ...(overlayStrategies !== undefined ? { overlay_strategies: overlayStrategies } : {}),
    ...(benchmarkTicker ? { benchmark_ticker: benchmarkTicker } : {}),
  };
}

export function decodeCustomPortfolioParam(token: string): UrlPortfolio | null {
  if (!token.startsWith(CUSTOM_TOKEN_PREFIX) || token.length > MAX_CUSTOM_TOKEN_CHARS) {
    return null;
  }
  const rawJson = fromBase64Url(token.slice(CUSTOM_TOKEN_PREFIX.length));
  if (!rawJson) return null;

  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    return null;
  }
  return decodeCompactPayloadObject(parsed, false);
}

function encodeCompressedShareEnvelope(envelope: CompressedShareEnvelope): string {
  const jsonBytes = new TextEncoder().encode(JSON.stringify(envelope));
  const deflated = deflateSync(jsonBytes, { level: 9 });
  return bytesToBase64Url(deflated);
}

const INFLATE_INPUT_CHUNK_BYTES = 64;

/**
 * Streams raw-DEFLATE decompression in bounded input chunks and aborts inside `ondata`
 * the moment cumulative output exceeds `maxBytes`, capping both CPU and heap allocation
 * against crafted decompression bombs.
 */
function inflateBounded(compressed: Uint8Array, maxBytes: number): Uint8Array | null {
  const chunks: Uint8Array[] = [];
  let totalBytes = 0;
  let exceeded = false;

  const inflater = new Inflate((chunk) => {
    totalBytes += chunk.byteLength;
    if (totalBytes > maxBytes) {
      exceeded = true;
      throw new Error('Decompressed share payload exceeds size cap');
    }
    chunks.push(chunk);
  });

  try {
    for (let offset = 0; offset < compressed.byteLength; offset += INFLATE_INPUT_CHUNK_BYTES) {
      const end = Math.min(offset + INFLATE_INPUT_CHUNK_BYTES, compressed.byteLength);
      inflater.push(compressed.subarray(offset, end), end === compressed.byteLength);
      if (exceeded) return null;
    }
    if (compressed.byteLength === 0) {
      inflater.push(compressed, true);
    }
  } catch {
    return null;
  }

  if (exceeded) return null;
  const out = new Uint8Array(totalBytes);
  let pos = 0;
  for (const chunk of chunks) {
    out.set(chunk, pos);
    pos += chunk.byteLength;
  }
  return out;
}

function decodeCompressedShareEnvelope(encoded: string): ChartUrlState | null {
  if (!encoded || encoded.length > MAX_COMPRESSED_TOKEN_CHARS) return null;
  const compressed = base64UrlToBytes(encoded);
  if (!compressed) return null;

  const inflated = inflateBounded(compressed, MAX_DECOMPRESSED_SHARE_BYTES);
  if (!inflated) return null;

  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(inflated));
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== 'object') return null;
  const obj = parsed as Record<string, unknown>;
  if (obj.v !== 1) return null;

  const builtInVisible: string[] = [];
  if (Array.isArray(obj.b)) {
    for (const rawTicker of obj.b) {
      if (typeof rawTicker === 'string') {
        const upper = rawTicker.trim().toUpperCase();
        if (
          upper &&
          upper !== 'PORTFOLIO' &&
          TICKER_PATTERN.test(upper) &&
          !builtInVisible.includes(upper)
        ) {
          builtInVisible.push(upper);
        }
      }
    }
  }

  const portfolios: UrlPortfolio[] = [];
  if (Array.isArray(obj.c)) {
    for (const rawItem of obj.c) {
      if (portfolios.length >= MAX_SHARED_PORTFOLIOS) break;
      const decoded = decodeCompactPayloadObject(rawItem, true);
      if (decoded) {
        portfolios.push(decoded);
      }
    }
  }

  const scale: ChartScale = obj.l === true ? 'log' : 'linear';
  const showRebalances = obj.t !== false;
  const startDate =
    typeof obj.s === 'string' && ISO_DATE_PATTERN.test(obj.s.trim()) ? obj.s.trim() : null;
  const endDate =
    typeof obj.e === 'string' && ISO_DATE_PATTERN.test(obj.e.trim()) ? obj.e.trim() : null;

  let selectedSeries: SelectedUrlSeries | null = null;
  if (typeof obj.sel === 'string') {
    const upper = obj.sel.trim().toUpperCase();
    if (upper && builtInVisible.includes(upper)) {
      selectedSeries = { kind: 'benchmark', ticker: upper };
    }
  } else if (
    typeof obj.sel === 'number' &&
    Number.isInteger(obj.sel) &&
    obj.sel >= 0 &&
    obj.sel < portfolios.length
  ) {
    selectedSeries = { kind: 'custom', index: obj.sel };
  }

  const hasSeries = builtInVisible.length > 0 || portfolios.length > 0;
  return {
    hasSeriesParam: hasSeries,
    hidden: hasSeries
      ? { ...hiddenMapFromVisible(builtInVisible), portfolio: true }
      : { ...hiddenMapFromVisible(DEFAULT_VISIBLE_SERIES), portfolio: true },
    benchmarkTicker: hasSeries ? (builtInVisible[0] ?? null) : DEFAULT_BENCHMARK_TICKER,
    benchmarkTickers: hasSeries ? builtInVisible : [DEFAULT_BENCHMARK_TICKER],
    portfolios,
    scale,
    showRebalances,
    startDate,
    endDate,
    selectedSeries,
  };
}

export function hiddenMapFromVisible(
  visibleKeys: readonly string[],
  allKeys: readonly string[] = ALL_KNOWN_SERIES
): Record<string, boolean> {
  const visibleSet = new Set(visibleKeys);
  const map: Record<string, boolean> = {};
  for (const key of allKeys) {
    if (!visibleSet.has(key)) {
      map[key] = true;
    }
  }
  return map;
}

export function parseChartUrlState(search: string): ChartUrlState {
  const params = new URLSearchParams(search);
  const rawCompressed = params.get('d');
  const scaleParam = params.get('scale');
  const ticksParam = params.get('ticks');
  const rawStart = params.get('start')?.trim() ?? '';
  const rawEnd = params.get('end')?.trim() ?? '';
  const startDate = ISO_DATE_PATTERN.test(rawStart) ? rawStart : null;
  const endDate = ISO_DATE_PATTERN.test(rawEnd) ? rawEnd : null;

  if (rawCompressed) {
    const decoded = decodeCompressedShareEnvelope(rawCompressed.trim());
    if (decoded) {
      return {
        ...decoded,
        scale: scaleParam === 'log' ? 'log' : decoded.scale,
        showRebalances: ticksParam === '0' ? false : decoded.showRebalances,
        startDate: startDate ?? decoded.startDate,
        endDate: endDate ?? decoded.endDate,
      };
    }
  }

  const rawSeries = params.get('data') ?? params.get('series');
  const scale: ChartScale = scaleParam === 'log' ? 'log' : 'linear';
  const showRebalances = ticksParam !== '0';

  if (rawSeries !== null) {
    const builtInVisible: string[] = [];
    const portfolios: UrlPortfolio[] = [];

    for (const rawToken of rawSeries.split(',')) {
      const trimmed = rawToken.trim();
      if (!trimmed) continue;

      if (trimmed.startsWith(CUSTOM_TOKEN_PREFIX)) {
        if (portfolios.length < MAX_SHARED_PORTFOLIOS) {
          const decoded = decodeCustomPortfolioParam(trimmed);
          if (decoded) {
            portfolios.push(decoded);
          }
        }
        continue;
      }

      const upper = trimmed.toUpperCase();
      if (upper !== 'PORTFOLIO' && TICKER_PATTERN.test(upper) && !builtInVisible.includes(upper)) {
        builtInVisible.push(upper);
      }
    }

    if (builtInVisible.length > 0 || portfolios.length > 0) {
      return {
        hasSeriesParam: true,
        hidden: { ...hiddenMapFromVisible(builtInVisible), portfolio: true },
        benchmarkTicker: builtInVisible[0] ?? null,
        benchmarkTickers: builtInVisible,
        portfolios,
        scale,
        showRebalances,
        startDate,
        endDate,
        selectedSeries: null,
      };
    }
  }

  return {
    hasSeriesParam: false,
    hidden: { ...hiddenMapFromVisible(DEFAULT_VISIBLE_SERIES), portfolio: true },
    benchmarkTicker: DEFAULT_BENCHMARK_TICKER,
    benchmarkTickers: [DEFAULT_BENCHMARK_TICKER],
    portfolios: [],
    scale,
    showRebalances,
    startDate,
    endDate,
    selectedSeries: null,
  };
}

export function buildChartSearchParams(
  allKeys: readonly string[],
  hidden: Record<string, boolean>,
  scale: ChartScale,
  showRebalances: boolean,
  dateRange?: { startDate?: string | null; endDate?: string | null },
  backtests?: readonly Backtest[],
  selectedKey?: string | null
): URLSearchParams {
  const params = new URLSearchParams();
  // Persist enabled built-in benchmarks and custom backtests in a single raw-deflated Base64url
  // `?d=` parameter so shared URLs stay compact and avoid `%3A`/`%2C` truncation in messengers.
  const visibleBuiltIns = allKeys.filter(
    (k) =>
      k !== 'portfolio' &&
      !k.startsWith('saved-') &&
      !k.startsWith('bt-') &&
      !k.startsWith('shared-') &&
      !hidden[k]
  );

  const visibleCustomBacktests = (backtests ?? []).filter((bt) => !hidden[backtestKey(bt)]);
  const visibleCustomPayloads: CompactCustomPortfolioPayload[] = visibleCustomBacktests.map((bt) =>
    buildCompactV1FromBacktest(bt)
  );

  let encodedSel: string | number | undefined;
  if (selectedKey) {
    if (visibleBuiltIns.includes(selectedKey)) {
      encodedSel = selectedKey;
    } else {
      const customIdx = visibleCustomBacktests.findIndex((bt) => backtestKey(bt) === selectedKey);
      if (customIdx >= 0) {
        encodedSel = customIdx;
      }
    }
  }

  const cleanStart = dateRange?.startDate?.trim() ?? '';
  const cleanEnd = dateRange?.endDate?.trim() ?? '';
  const validStart = ISO_DATE_PATTERN.test(cleanStart) ? cleanStart : undefined;
  const validEnd = ISO_DATE_PATTERN.test(cleanEnd) ? cleanEnd : undefined;

  if (
    visibleBuiltIns.length === 0 &&
    visibleCustomPayloads.length === 0 &&
    scale === 'linear' &&
    showRebalances &&
    !validStart &&
    !validEnd
  ) {
    return params;
  }

  const envelope: CompressedShareEnvelope = {
    v: 1,
    ...(visibleBuiltIns.length > 0 ? { b: visibleBuiltIns } : {}),
    ...(visibleCustomPayloads.length > 0 ? { c: visibleCustomPayloads } : {}),
    ...(scale === 'log' ? { l: true } : {}),
    ...(!showRebalances ? { t: false } : {}),
    ...(validStart ? { s: validStart } : {}),
    ...(validEnd ? { e: validEnd } : {}),
    ...(encodedSel !== undefined ? { sel: encodedSel } : {}),
  };

  params.set('d', encodeCompressedShareEnvelope(envelope));
  return params;
}

export function syncChartUrlState(
  allKeys: readonly string[],
  hidden: Record<string, boolean>,
  scale: ChartScale,
  showRebalances: boolean,
  dateRange?: { startDate?: string | null; endDate?: string | null },
  backtests?: readonly Backtest[],
  selectedKey?: string | null
): void {
  const url = new URL(window.location.href);
  const nextParams = buildChartSearchParams(
    allKeys,
    hidden,
    scale,
    showRebalances,
    dateRange,
    backtests,
    selectedKey
  );
  url.search = nextParams.toString();
  window.history.replaceState(null, '', url.toString());
}

export function pickHighestSharpeVisible(
  resp: BacktestResponse,
  hidden: Record<string, boolean>
): string {
  const candidates: Array<{ key: string; sharpe: number }> = [
    { key: 'portfolio', sharpe: resp.portfolio.metrics.sharpe_ratio },
    ...resp.benchmarks.map((b) => ({ key: b.ticker, sharpe: b.metrics.sharpe_ratio })),
  ];
  const visible = candidates.filter((c) => !hidden[c.key]);
  const pool = visible.length > 0 ? visible : candidates;
  return pool.reduce((best, cur) => (cur.sharpe > best.sharpe ? cur : best)).key;
}
