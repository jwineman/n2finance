import type {
  BackfillSource,
  InceptionMode,
  Portfolio,
  PriceFeedRule,
  SpliceBoundary,
} from '../../types';
import { getStorage, ISO_DATE_PATTERN } from '../../utils';
import {
  isValidTickerSymbol,
  normalizeTickerSymbol,
  parseDefiLlamaTickerInput,
  parseOnChainTickerInput,
} from '../tickerSymbol';
import { isValidPortfolio, normalizePortfolio } from './portfolio';

export const PRICE_FEEDS_STORAGE_KEY = 'portfolio-backtester:price-feeds:v1';
export const MAX_PRICE_FEED_OVERRIDES = 32;
export const MAX_USER_PORTFOLIO_BACKFILLS = 8;
export const MAX_PRICE_FEED_FEE_DRAG_BPS = 2500;
export const MAX_PRICE_FEED_CHAIN_DEPTH = 4;
const RESERVED_RISK_FREE_TICKER = '^IRX';
const MAX_BACKFILL_PORTFOLIO_DEPTH = 8;
const MAX_BACKFILL_PORTFOLIO_SLICES = 20;
const MAX_BACKFILL_PORTFOLIO_NODES = 40;

export interface BuiltInStoredIndex {
  readonly symbol: string;
  readonly label: string;
  readonly description: string;
  readonly linkedEtfs: readonly string[];
}

export const BUILT_IN_STORED_INDEXES: readonly BuiltInStoredIndex[] = [
  {
    symbol: 'IDX-MARNX',
    label: 'MARNX',
    description: 'Convergence Long/Short Equity predecessor mutual fund NAV',
    linkedEtfs: ['CLSE'],
  },
  {
    symbol: 'IDX-KF-USSV',
    label: 'Ken French US Small Value',
    description: 'Kenneth French US Small Value daily total-return index',
    linkedEtfs: ['AVUV'],
  },
  {
    symbol: 'IDX-KF-INTLSV',
    label: 'Ken French Intl Small Value',
    description: 'Kenneth French Developed ex-US Small Value daily total-return index',
    linkedEtfs: ['AVDV'],
  },
  {
    symbol: 'IDX-KF-USMOM',
    label: 'Ken French US Momentum',
    description: 'Kenneth French US Top-Decile Momentum daily total-return index',
    linkedEtfs: ['SPMO'],
  },
];

function makeStackedBackfillPortfolio(
  name: string,
  legA: string,
  legB: string,
  targetLeverage: number,
  spreadPct: number
): Portfolio {
  return {
    name,
    slices: [
      { kind: 'ticker', symbol: legA, weight: 50 },
      { kind: 'ticker', symbol: legB, weight: 50 },
    ],
    strategies: [
      {
        kind: 'leverage',
        name: `Fixed Leverage ${targetLeverage}x Monthly (^IRX + ${spreadPct}%)`,
        mode: {
          mode: 'fixed_ratio',
          target_leverage: targetLeverage,
          check_frequency: 'monthly',
        },
        borrow_rate: {
          kind: 'risk_free_plus_spread',
          spread_pct: spreadPct,
        },
      },
      {
        kind: 'drift_band_rebalance',
        name: 'Drift Band ±5%',
        threshold_pct: 5,
      },
    ],
  };
}

function makeDbmfBackfillPortfolio(): Portfolio {
  return {
    name: 'CTA Mutual Fund Basket (1.35x)',
    slices: [
      { kind: 'ticker', symbol: 'RYMFX', weight: 25 },
      { kind: 'ticker', symbol: 'AQMIX', weight: 25 },
      { kind: 'ticker', symbol: 'PQTIX', weight: 25 },
      { kind: 'ticker', symbol: 'ABYIX', weight: 25 },
    ],
    strategies: [
      {
        kind: 'leverage',
        name: 'Fixed Leverage 1.35x Daily (^IRX + 0%)',
        mode: {
          mode: 'fixed_ratio',
          target_leverage: 1.35,
          check_frequency: 'daily',
        },
        borrow_rate: {
          kind: 'risk_free_plus_spread',
          spread_pct: 0,
        },
      },
      {
        kind: 'time_based_rebalance',
        name: 'Rebalance Daily',
        schedule: {
          mode: 'calendar',
          cadence: 'daily',
        },
      },
    ],
  };
}

/**
 * Built-in catalog defaults mirroring `core/src/catalog.rs` (`AssetCatalog::default()`).
 */
export const DEFAULT_PRICE_FEEDS: Readonly<Record<string, PriceFeedRule>> = {
  GLDM: { kind: 'proxy', source_symbol: 'GLD' },
  IBIT: { kind: 'proxy', source_symbol: 'BTC-USD' },
  ETHB: { kind: 'proxy', source_symbol: 'ETH-USD' },
  CLSE: {
    kind: 'stitch',
    source: { kind: 'stored_index', symbol: 'IDX-MARNX' },
    label: 'MARNX',
    fee_drag_bps: 0,
    boundary: { kind: 'live_inception' },
  },
  AVUV: {
    kind: 'stitch',
    source: { kind: 'stored_index', symbol: 'IDX-KF-USSV' },
    label: 'Ken French US Small Value',
    fee_drag_bps: 25,
    boundary: { kind: 'live_inception' },
  },
  AVDV: {
    kind: 'stitch',
    source: { kind: 'stored_index', symbol: 'IDX-KF-INTLSV' },
    label: 'Ken French Intl Small Value',
    fee_drag_bps: 36,
    boundary: { kind: 'live_inception' },
  },
  SPMO: {
    kind: 'stitch',
    source: { kind: 'stored_index', symbol: 'IDX-KF-USMOM' },
    label: 'Ken French US Momentum',
    fee_drag_bps: 13,
    boundary: { kind: 'live_inception' },
  },
  DBMF: {
    kind: 'stitch',
    source: {
      kind: 'portfolio',
      portfolio: makeDbmfBackfillPortfolio(),
      inception_mode: 'available_slices',
    },
    label: 'CTA Mutual Fund Basket (1.35x)',
    fee_drag_bps: -75,
    boundary: { kind: 'live_inception' },
  },
  GDE: {
    kind: 'stitch',
    source: {
      kind: 'portfolio',
      portfolio: makeStackedBackfillPortfolio('90% SPY + 90% GLD', 'SPY', 'GLD', 1.8, 0.25),
    },
    label: '90% SPY + 90% GLD',
    fee_drag_bps: 0,
    boundary: { kind: 'live_inception' },
  },
  RSBT: {
    kind: 'stitch',
    source: {
      kind: 'portfolio',
      portfolio: makeStackedBackfillPortfolio('100% BND + 100% DBMF', 'BND', 'DBMF', 2, 0.15),
    },
    label: '100% BND + 100% DBMF',
    fee_drag_bps: 0,
    boundary: { kind: 'live_inception' },
  },
  RSST: {
    kind: 'stitch',
    source: {
      kind: 'portfolio',
      portfolio: makeStackedBackfillPortfolio('100% SPY + 100% DBMF', 'SPY', 'DBMF', 2, 0.15),
    },
    label: '100% SPY + 100% DBMF',
    fee_drag_bps: 0,
    boundary: { kind: 'live_inception' },
  },
};

export function isValidStoredIndexSymbol(raw: string): boolean {
  const trimmed = raw.trim().toUpperCase();
  return /^IDX-[A-Z0-9_-]{1,28}$/.test(trimmed);
}

function isValidCalendarIsoDate(raw: string): boolean {
  const trimmed = raw.trim();
  if (!ISO_DATE_PATTERN.test(trimmed)) return false;
  const [yStr, mStr, dStr] = trimmed.split('-');
  const year = Number(yStr);
  const month = Number(mStr);
  const day = Number(dStr);
  const dt = new Date(Date.UTC(year, month - 1, day));
  return (
    dt.getUTCFullYear() === year &&
    dt.getUTCMonth() === month - 1 &&
    dt.getUTCDate() === day
  );
}

function isValidSpliceBoundary(raw: unknown): raw is SpliceBoundary {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (c.kind === 'live_inception') return true;
  if (c.kind === 'before_date') {
    return typeof c.date === 'string' && isValidCalendarIsoDate(c.date);
  }
  return false;
}

function validateBackfillPortfolioTree(
  portfolio: Portfolio,
  depth: number,
  nodeCounter: { count: number }
): boolean {
  if (depth > MAX_BACKFILL_PORTFOLIO_DEPTH) return false;
  nodeCounter.count += 1;
  if (nodeCounter.count > MAX_BACKFILL_PORTFOLIO_NODES) return false;
  if (portfolio.slices.length === 0 || portfolio.slices.length > MAX_BACKFILL_PORTFOLIO_SLICES) {
    return false;
  }

  let weightSum = 0;
  const siblingTickers = new Set<string>();
  for (const slice of portfolio.slices) {
    if (!Number.isFinite(slice.weight) || slice.weight <= 0) return false;
    weightSum += slice.weight;
    if (slice.kind === 'ticker') {
      if (!isValidTickerSymbol(slice.symbol)) return false;
      const norm = normalizeTickerSymbol(slice.symbol);
      if (siblingTickers.has(norm)) return false;
      siblingTickers.add(norm);
    } else {
      if (!validateBackfillPortfolioTree(slice.portfolio, depth + 1, nodeCounter)) return false;
    }
  }
  if (Math.abs(weightSum - 100) > 0.05) return false;

  if (portfolio.strategies) {
    for (const strategy of portfolio.strategies) {
      if (
        strategy.kind === 'trend_following' &&
        strategy.cash_ticker !== undefined &&
        strategy.cash_ticker !== null &&
        strategy.cash_ticker.trim().length > 0 &&
        !isValidTickerSymbol(strategy.cash_ticker)
      ) {
        return false;
      }
    }
  }
  return true;
}

function isValidBackfillSource(raw: unknown): raw is BackfillSource {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (c.kind === 'ticker') {
    return typeof c.symbol === 'string' && isValidTickerSymbol(c.symbol);
  }
  if (c.kind === 'stored_index') {
    return typeof c.symbol === 'string' && isValidStoredIndexSymbol(c.symbol);
  }
  if (c.kind === 'portfolio') {
    const validMode =
      c.inception_mode === undefined ||
      c.inception_mode === 'common_start' ||
      c.inception_mode === 'available_slices';
    return (
      validMode &&
      isValidPortfolio(c.portfolio) &&
      validateBackfillPortfolioTree(c.portfolio, 0, { count: 0 })
    );
  }
  return false;
}

export function isValidPriceFeedRule(raw: unknown): raw is PriceFeedRule {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (c.kind === 'direct') return true;
  if (c.kind === 'proxy') {
    return (
      typeof c.source_symbol === 'string' &&
      isValidTickerSymbol(c.source_symbol) &&
      (c.label === undefined || typeof c.label === 'string')
    );
  }
  if (c.kind === 'stitch') {
    const bps = c.fee_drag_bps ?? 0;
    return (
      isValidBackfillSource(c.source) &&
      typeof c.label === 'string' &&
      typeof bps === 'number' &&
      Number.isFinite(bps) &&
      bps >= -MAX_PRICE_FEED_FEE_DRAG_BPS &&
      bps <= MAX_PRICE_FEED_FEE_DRAG_BPS &&
      (c.boundary === undefined || isValidSpliceBoundary(c.boundary))
    );
  }
  return false;
}

export function normalizePriceFeedRule(rule: PriceFeedRule): PriceFeedRule {
  if (rule.kind === 'direct') {
    return { kind: 'direct' };
  }
  if (rule.kind === 'proxy') {
    const sourceSymbol = normalizeTickerSymbol(rule.source_symbol);
    const trimmedLabel = rule.label?.trim();
    return {
      kind: 'proxy',
      source_symbol: sourceSymbol,
      ...(trimmedLabel && trimmedLabel !== sourceSymbol ? { label: trimmedLabel.slice(0, 80) } : {}),
    };
  }
  const source: BackfillSource =
    rule.source.kind === 'ticker'
      ? { kind: 'ticker', symbol: normalizeTickerSymbol(rule.source.symbol) }
      : rule.source.kind === 'stored_index'
        ? { kind: 'stored_index', symbol: rule.source.symbol.trim().toUpperCase() }
        : {
            kind: 'portfolio',
            portfolio: normalizePortfolio(rule.source.portfolio),
            ...(rule.source.inception_mode === 'available_slices'
              ? { inception_mode: 'available_slices' as InceptionMode }
              : {}),
          };

  const fallbackLabel =
    source.kind === 'portfolio' ? source.portfolio.name : source.symbol;
  const cleanLabel = (rule.label.trim() || fallbackLabel).slice(0, 80);
  const cleanBps = Number(
    Math.min(
      MAX_PRICE_FEED_FEE_DRAG_BPS,
      Math.max(-MAX_PRICE_FEED_FEE_DRAG_BPS, rule.fee_drag_bps || 0)
    ).toFixed(4)
  );
  const boundary: SpliceBoundary =
    rule.boundary?.kind === 'before_date'
      ? { kind: 'before_date', date: rule.boundary.date.trim() }
      : { kind: 'live_inception' };

  return {
    kind: 'stitch',
    source,
    label: cleanLabel,
    fee_drag_bps: cleanBps,
    boundary,
  };
}

export function priceFeedRulesEqual(a: PriceFeedRule, b: PriceFeedRule): boolean {
  return JSON.stringify(normalizePriceFeedRule(a)) === JSON.stringify(normalizePriceFeedRule(b));
}

function collectLeafTickersInto(portfolio: Portfolio, out: Set<string>): void {
  for (const slice of portfolio.slices) {
    if (slice.kind === 'ticker') {
      out.add(normalizeTickerSymbol(slice.symbol));
    } else {
      collectLeafTickersInto(slice.portfolio, out);
    }
  }
  if (portfolio.strategies) {
    for (const strategy of portfolio.strategies) {
      if (
        strategy.kind === 'trend_following' &&
        strategy.cash_ticker &&
        strategy.cash_ticker.trim().length > 0
      ) {
        out.add(normalizeTickerSymbol(strategy.cash_ticker));
      }
    }
  }
}

function collectLeafTickers(portfolio: Portfolio): string[] {
  const seen = new Set<string>();
  collectLeafTickersInto(portfolio, seen);
  return [...seen];
}

function ruleDependencies(rule: PriceFeedRule): string[] {
  if (rule.kind === 'proxy') return [normalizeTickerSymbol(rule.source_symbol)];
  if (rule.kind === 'stitch') {
    if (rule.source.kind === 'ticker') return [normalizeTickerSymbol(rule.source.symbol)];
    if (rule.source.kind === 'portfolio') return collectLeafTickers(rule.source.portfolio);
  }
  return [];
}

function detectPriceFeedCycle(effective: Readonly<Record<string, PriceFeedRule>>): string | null {
  // 3-color memoized DFS computing exact longest chain height in O(V + E), preventing
  // exponential blowup on diamond/fan-out synthetic portfolio DAGs.
  const visiting = new Set<string>();
  const memoHeight = new Map<string, number>();

  function dfs(node: string): { ok: true; height: number } | { ok: false; error: string } {
    const cached = memoHeight.get(node);
    if (cached !== undefined) {
      return { ok: true, height: cached };
    }
    if (visiting.has(node)) {
      return { ok: false, error: `Cyclic price feed detected involving "${node}".` };
    }
    if (!Object.hasOwn(effective, node)) {
      memoHeight.set(node, 0);
      return { ok: true, height: 0 };
    }
    const rule = effective[node];
    visiting.add(node);
    let maxChildHeight = -1;
    for (const dep of ruleDependencies(rule)) {
      const res = dfs(dep);
      if (!res.ok) return res;
      if (res.height > maxChildHeight) {
        maxChildHeight = res.height;
      }
    }
    visiting.delete(node);

    const height = maxChildHeight < 0 ? 0 : maxChildHeight + 1;
    if (height > MAX_PRICE_FEED_CHAIN_DEPTH) {
      return {
        ok: false,
        error: `Price feed chain for "${node}" exceeds maximum depth of ${MAX_PRICE_FEED_CHAIN_DEPTH}.`,
      };
    }
    memoHeight.set(node, height);
    return { ok: true, height };
  }

  for (const ticker of Object.keys(effective)) {
    const res = dfs(ticker);
    if (!res.ok) return res.error;
  }
  return null;
}

function countUserPortfolioBackfills(overrides: Readonly<Record<string, PriceFeedRule>>): number {
  let count = 0;
  for (const rule of Object.values(overrides)) {
    if (rule.kind === 'stitch' && rule.source.kind === 'portfolio') {
      count += 1;
    }
  }
  return count;
}

export function sanitizePriceFeedOverrides(raw: unknown): Record<string, PriceFeedRule> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
  const out: Record<string, PriceFeedRule> = {};
  let count = 0;
  let portfolioBackfillCount = 0;
  for (const [rawKey, rawRule] of Object.entries(raw as Record<string, unknown>)) {
    if (count >= MAX_PRICE_FEED_OVERRIDES) break;
    if (!isValidTickerSymbol(rawKey) || !isValidPriceFeedRule(rawRule)) continue;
    const key = normalizeTickerSymbol(rawKey);
    if (key === RESERVED_RISK_FREE_TICKER) continue;
    const cleanRule = normalizePriceFeedRule(rawRule);
    const defaultRule = Object.hasOwn(DEFAULT_PRICE_FEEDS, key)
      ? DEFAULT_PRICE_FEEDS[key]
      : undefined;
    if (defaultRule && priceFeedRulesEqual(cleanRule, defaultRule)) continue;
    if (cleanRule.kind === 'stitch' && cleanRule.source.kind === 'portfolio') {
      if (portfolioBackfillCount >= MAX_USER_PORTFOLIO_BACKFILLS) continue;
      portfolioBackfillCount += 1;
    }
    out[key] = cleanRule;
    count += 1;
  }
  const effective: Record<string, PriceFeedRule> = { ...DEFAULT_PRICE_FEEDS, ...out };
  if (detectPriceFeedCycle(effective)) {
    return {};
  }
  return out;
}

export function validatePriceFeedOverride(
  currentOverrides: Readonly<Record<string, PriceFeedRule>>,
  rawTarget: string,
  rawRule: PriceFeedRule
):
  | { ok: true; normalizedTarget: string; normalizedRule: PriceFeedRule }
  | { ok: false; error: string } {
  if (!isValidTickerSymbol(rawTarget)) {
    return {
      ok: false,
      error: 'Enter a valid target ticker (e.g. GLDM, IBIT, base:0x…, or dl:coingecko:…).',
    };
  }
  const target = normalizeTickerSymbol(rawTarget);
  if (target === RESERVED_RISK_FREE_TICKER) {
    return {
      ok: false,
      error: `"${RESERVED_RISK_FREE_TICKER}" is reserved for the risk-free rate benchmark and cannot be overridden.`,
    };
  }
  if (!isValidPriceFeedRule(rawRule)) {
    return { ok: false, error: 'Price feed rule contains invalid source, fee drag, or cutoff date.' };
  }
  const normalizedRule = normalizePriceFeedRule(rawRule);

  if (normalizedRule.kind === 'proxy' && normalizedRule.source_symbol === target) {
    return { ok: false, error: `Proxy for "${target}" cannot reference itself.` };
  }
  if (normalizedRule.kind === 'stitch') {
    if (normalizedRule.source.kind === 'ticker' && normalizedRule.source.symbol === target) {
      return { ok: false, error: `Pre-inception stitch for "${target}" cannot reference itself.` };
    }
    if (
      normalizedRule.source.kind === 'portfolio' &&
      collectLeafTickers(normalizedRule.source.portfolio).includes(target)
    ) {
      return {
        ok: false,
        error: `Synthetic portfolio for "${target}" cannot hold "${target}" inside its allocations.`,
      };
    }
  }

  const nextOverrides = applyPriceFeedOverride(currentOverrides, target, normalizedRule);
  if (Object.keys(nextOverrides).length > MAX_PRICE_FEED_OVERRIDES) {
    return {
      ok: false,
      error: `At most ${MAX_PRICE_FEED_OVERRIDES} custom price feed rules can be saved at once.`,
    };
  }
  if (countUserPortfolioBackfills(nextOverrides) > MAX_USER_PORTFOLIO_BACKFILLS) {
    return {
      ok: false,
      error: `At most ${MAX_USER_PORTFOLIO_BACKFILLS} custom synthetic portfolio backfills can be saved at once.`,
    };
  }

  const effective: Record<string, PriceFeedRule> = { ...DEFAULT_PRICE_FEEDS, ...nextOverrides };
  const cycleErr = detectPriceFeedCycle(effective);
  if (cycleErr) {
    return { ok: false, error: cycleErr };
  }

  return { ok: true, normalizedTarget: target, normalizedRule };
}

export function applyPriceFeedOverride(
  overrides: Readonly<Record<string, PriceFeedRule>>,
  targetSymbol: string,
  rule: PriceFeedRule
): Record<string, PriceFeedRule> {
  const key = normalizeTickerSymbol(targetSymbol);
  const clean = normalizePriceFeedRule(rule);
  const next = { ...overrides };
  const defaultRule = Object.hasOwn(DEFAULT_PRICE_FEEDS, key)
    ? DEFAULT_PRICE_FEEDS[key]
    : undefined;
  if (defaultRule && priceFeedRulesEqual(clean, defaultRule)) {
    delete next[key];
  } else {
    next[key] = clean;
  }
  return next;
}

export function removeOrDisablePriceFeed(
  overrides: Readonly<Record<string, PriceFeedRule>>,
  targetSymbol: string
): Record<string, PriceFeedRule> {
  const key = normalizeTickerSymbol(targetSymbol);
  const next = { ...overrides };
  if (Object.hasOwn(DEFAULT_PRICE_FEEDS, key)) {
    next[key] = { kind: 'direct' };
  } else {
    delete next[key];
  }
  return next;
}

export function resetPriceFeedToDefault(
  overrides: Readonly<Record<string, PriceFeedRule>>,
  targetSymbol: string
): Record<string, PriceFeedRule> {
  const key = normalizeTickerSymbol(targetSymbol);
  if (!Object.hasOwn(overrides, key)) return { ...overrides };
  const next = { ...overrides };
  delete next[key];
  return next;
}

export type PriceFeedEntryStatus = 'default' | 'modified' | 'custom' | 'disabled';

export interface PriceFeedEntry {
  readonly ticker: string;
  readonly rule: PriceFeedRule;
  readonly status: PriceFeedEntryStatus;
  readonly defaultRule?: PriceFeedRule;
}

export function resolveEffectivePriceFeeds(
  overrides: Readonly<Record<string, PriceFeedRule>>
): PriceFeedEntry[] {
  const entries: PriceFeedEntry[] = [];
  const seen = new Set<string>();

  // Custom non-default rules first so newly added feeds are immediately visible at the top
  for (const [ticker, rule] of Object.entries(overrides)) {
    if (ticker in DEFAULT_PRICE_FEEDS) continue;
    seen.add(ticker);
    entries.push({
      ticker,
      rule,
      status: rule.kind === 'direct' ? 'disabled' : 'custom',
    });
  }

  for (const [ticker, defaultRule] of Object.entries(DEFAULT_PRICE_FEEDS)) {
    seen.add(ticker);
    const override = overrides[ticker];
    if (!override) {
      entries.push({ ticker, rule: defaultRule, status: 'default', defaultRule });
    } else if (override.kind === 'direct') {
      entries.push({ ticker, rule: override, status: 'disabled', defaultRule });
    } else {
      entries.push({ ticker, rule: override, status: 'modified', defaultRule });
    }
  }

  return entries;
}

export function describeSourceProvider(symbol: string): 'Yahoo / Market' | 'DefiLlama' | 'On-Chain DEX' {
  if (parseDefiLlamaTickerInput(symbol)) return 'DefiLlama';
  if (parseOnChainTickerInput(symbol)) return 'On-Chain DEX';
  return 'Yahoo / Market';
}

export function formatPriceFeedSummary(rule: PriceFeedRule): string {
  if (rule.kind === 'direct') {
    return 'Raw live feed only (default proxy/backfill disabled)';
  }
  if (rule.kind === 'proxy') {
    const labelPart =
      rule.label && rule.label !== rule.source_symbol ? ` (${rule.label})` : '';
    return `Full history → ${rule.source_symbol}${labelPart}`;
  }
  const sourcePart =
    rule.source.kind === 'ticker'
      ? rule.source.symbol
      : rule.source.kind === 'stored_index'
        ? `${rule.label} (${rule.source.symbol})`
        : `Synthetic portfolio (${rule.source.portfolio.name}${
            rule.source.inception_mode === 'available_slices' ? ' · staggered inception' : ''
          })`;
  const boundaryPart =
    rule.boundary.kind === 'before_date'
      ? `before ${rule.boundary.date}`
      : 'before live inception';
  const feePart =
    rule.fee_drag_bps > 0
      ? ` · ${rule.fee_drag_bps} bps/yr drag`
      : rule.fee_drag_bps < 0
        ? ` · +${Math.abs(rule.fee_drag_bps)} bps/yr fee addback`
        : '';
  return `Stitch ${sourcePart} ${boundaryPart}${feePart}`;
}

export function priceFeedOverridesSignature(
  overrides: Readonly<Record<string, PriceFeedRule>>
): string {
  const keys = Object.keys(overrides).sort();
  if (keys.length === 0) return '';
  const ordered: Record<string, PriceFeedRule> = {};
  for (const key of keys) {
    ordered[key] = normalizePriceFeedRule(overrides[key]);
  }
  return JSON.stringify(ordered);
}

export function loadPriceFeedOverrides(storage?: Storage): Record<string, PriceFeedRule> {
  const store = getStorage(storage);
  if (!store) return {};
  try {
    const raw = store.getItem(PRICE_FEEDS_STORAGE_KEY);
    if (!raw) return {};
    return sanitizePriceFeedOverrides(JSON.parse(raw));
  } catch {
    return {};
  }
}

export function persistPriceFeedOverrides(
  overrides: Readonly<Record<string, PriceFeedRule>>,
  storage?: Storage
): void {
  const store = getStorage(storage);
  if (!store) return;
  try {
    if (Object.keys(overrides).length === 0) {
      store.removeItem(PRICE_FEEDS_STORAGE_KEY);
    } else {
      store.setItem(PRICE_FEEDS_STORAGE_KEY, JSON.stringify(overrides));
    }
  } catch {
    // Ignore storage quota or private-browsing errors
  }
}
