import type {
  AllocationInput,
  BacktestPoint,
  BacktestResponse,
  BenchmarksResponse,
  ChartPoint,
  CommonBacktestView,
  DailyRealizedGains,
  DcaSummary,
  PerformanceMetrics,
  Portfolio,
  PortfolioSlice,
  RebalanceEvent,
  RiskFreeRate,
  SeriesEntry,
  Strategy,
  StrategyTelemetryPoint,
  TaxDragSummary,
  TickerCoverage,
} from '../types';
import {
  formatTickerDisplay,
  normalizeTickerSymbol,
  rememberTickerDisplayLabelsFromCoverage,
} from './tickerSymbol';
import {
  DEFAULT_RISK_FREE_RATE_PCT,
  getStorage,
  ISO_DATE_PATTERN,
  normalizeName,
} from '../utils';
import {
  BENCHMARK_SERIES_COLORS,
  savedPortfolioColor as pickPortfolioSeriesColor,
} from './seriesColors';
import {
  dedupeStrategyValues,
  isValidStrategy,
  normalizePortfolio,
  portfolioKey,
  portfolioSignature,
  replacePortfolioInTree,
  strategyKey,
} from './strategyStore';

export type { BacktestPoint, Portfolio, PortfolioSlice };

export const PORTFOLIOS_STORAGE_KEY = 'portfolio-backtester:saved-portfolios:v1';
export const MAX_SAVED_PORTFOLIOS = 12;
export const MAX_SAVED_BACKTESTS = 12;
export const DEFAULT_BACKTEST_BENCHMARK = 'VT';

/** A distinct immutable backtest run pairing a `Portfolio` value with optional overlay strategies. */
export interface Backtest {
  portfolio: Portfolio;
  /** User-added strategies executed on top of the portfolio's native strategies (e.g. DCA, Drift Rebalance). */
  overlay_strategies: Strategy[];
  /** Benchmark ticker compared against this backtest (defaults to `'VT'`). */
  benchmark_ticker?: string;
  initial_capital: number;
  risk_free_rate: RiskFreeRate;
  align_to_benchmarks: boolean;
  start_date: string | null;
  end_date: string | null;
}

export function resolveBacktestBenchmarkTicker(
  backtest: Pick<Backtest, 'benchmark_ticker'>
): string {
  const clean = backtest.benchmark_ticker ? normalizeTickerSymbol(backtest.benchmark_ticker) : '';
  return clean || DEFAULT_BACKTEST_BENCHMARK;
}

/**
 * Collects unique normalized benchmark tickers across the given backtests (preserving first-seen order).
 * Falls back to deduplicated `fallbackTickers` (default `['VT']`) when no backtests are provided.
 */
export function collectUniqueBenchmarkTickers(
  backtests: readonly Pick<Backtest, 'benchmark_ticker'>[],
  fallbackTickers: readonly string[] = [DEFAULT_BACKTEST_BENCHMARK]
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  const pushUnique = (raw: string) => {
    const clean = normalizeTickerSymbol(raw);
    if (!clean || seen.has(clean)) return;
    seen.add(clean);
    out.push(clean);
  };

  if (backtests.length > 0) {
    for (const bt of backtests) {
      pushUnique(resolveBacktestBenchmarkTicker(bt));
    }
  } else {
    for (const ticker of fallbackTickers) {
      pushUnique(ticker);
    }
  }

  if (out.length === 0) {
    out.push(DEFAULT_BACKTEST_BENCHMARK);
  }
  return out;
}

export interface BacktestSnapshot {
  start_date: string;
  end_date: string;
  subtitle: string;
  expense_ratio_pct: number | null;
  risk_free_rate?: RiskFreeRate;
  risk_free_rate_pct: number;
  limiting_ticker?: string;
  ticker_coverage?: TickerCoverage[];
  metrics: PerformanceMetrics;
  allocations: AllocationInput[];
  rebalance_count: number;
  rebalance_events: RebalanceEvent[];
  realized_gains?: DailyRealizedGains[];
  tax_drag_summary?: TaxDragSummary;
  points: BacktestPoint[];
  strategies?: string[];
  strategy_telemetry?: StrategyTelemetryPoint[];
  dca_summary?: DcaSummary;
}

export interface ChartDateRange {
  startDate?: string | null;
  endDate?: string | null;
}

export interface MergeViewOptions {
  hidden?: Record<string, boolean>;
  alignToCommonWindow?: boolean;
  dcaMode?: 'dollar' | 'twr';
  dateRange?: ChartDateRange;
  resolveBacktestLabel?: (backtest: Backtest) => string;
}

function isValidAllocation(raw: unknown): raw is AllocationInput {
  if (!raw || typeof raw !== 'object') return false;
  const candidate = raw as Record<string, unknown>;
  return (
    typeof candidate.ticker === 'string' &&
    candidate.ticker.trim().length > 0 &&
    typeof candidate.weight === 'number' &&
    Number.isFinite(candidate.weight) &&
    candidate.weight > 0
  );
}

function isValidPortfolioSlice(raw: unknown, depth: number): raw is PortfolioSlice {
  if (depth > 8 || !raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (typeof c.weight !== 'number' || !Number.isFinite(c.weight) || c.weight <= 0) return false;
  if (c.kind === 'ticker') {
    return typeof c.symbol === 'string' && c.symbol.trim().length > 0;
  }
  if (c.kind === 'portfolio') {
    return isValidPortfolio(c.portfolio, depth + 1);
  }
  return false;
}

export function isValidPortfolio(raw: unknown, depth = 0): raw is Portfolio {
  if (depth > 8 || !raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return (
    typeof c.name === 'string' &&
    c.name.trim().length > 0 &&
    Array.isArray(c.slices) &&
    c.slices.length > 0 &&
    c.slices.every((s) => isValidPortfolioSlice(s, depth)) &&
    (c.strategies === undefined ||
      (Array.isArray(c.strategies) && c.strategies.every(isValidStrategy)))
  );
}

interface LegacyPortfolioRecord {
  id: string;
  name: string;
  allocations: AllocationInput[];
  slices?: Array<
    | { kind: 'ticker'; symbol: string; weight: number }
    | { kind: 'portfolio'; portfolio_id: string; weight: number }
  >;
  native_strategies?: Strategy[];
  native_strategy_ids?: string[];
}

function isLegacyPortfolioSlice(
  raw: unknown
): raw is
  | { kind: 'ticker'; symbol: string; weight: number }
  | { kind: 'portfolio'; portfolio_id: string; weight: number } {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (typeof c.weight !== 'number' || !Number.isFinite(c.weight) || c.weight <= 0) return false;
  if (c.kind === 'ticker') {
    return typeof c.symbol === 'string' && c.symbol.trim().length > 0;
  }
  if (c.kind === 'portfolio') {
    return typeof c.portfolio_id === 'string' && c.portfolio_id.startsWith('saved-');
  }
  return false;
}

function isLegacyPortfolioRecord(raw: unknown): raw is LegacyPortfolioRecord {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return (
    typeof c.id === 'string' &&
    c.id.startsWith('saved-') &&
    typeof c.name === 'string' &&
    c.name.trim().length > 0 &&
    Array.isArray(c.allocations) &&
    c.allocations.length > 0 &&
    c.allocations.every(isValidAllocation) &&
    (c.slices === undefined ||
      (Array.isArray(c.slices) && c.slices.length > 0 && c.slices.every(isLegacyPortfolioSlice)))
  );
}

function migrateLegacyPortfolios(
  records: readonly LegacyPortfolioRecord[],
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): Portfolio[] {
  const byId = new Map(records.map((r) => [r.id, r]));

  function resolveLegacy(rec: LegacyPortfolioRecord, ancestry: Set<string>, depth: number): Portfolio | null {
    if (depth > 8) return null;
    const rawSlices =
      rec.slices && rec.slices.length > 0
        ? rec.slices
        : rec.allocations.map((a) => ({
            kind: 'ticker' as const,
            symbol: normalizeTickerSymbol(a.ticker),
            weight: a.weight,
          }));

    const slices: PortfolioSlice[] = [];
    for (const s of rawSlices) {
      if (s.kind === 'ticker') {
        slices.push({
          kind: 'ticker',
          symbol: normalizeTickerSymbol(s.symbol),
          weight: s.weight,
        });
      } else {
        if (ancestry.has(s.portfolio_id)) return null;
        const child = byId.get(s.portfolio_id);
        if (!child) return null;
        const nextAncestry = new Set(ancestry);
        nextAncestry.add(child.id);
        const resolvedChild = resolveLegacy(child, nextAncestry, depth + 1);
        if (!resolvedChild) return null;
        slices.push({ kind: 'portfolio', portfolio: resolvedChild, weight: s.weight });
      }
    }

    let strategies: Strategy[] = [];
    if (Array.isArray(rec.native_strategies) && rec.native_strategies.every(isValidStrategy)) {
      strategies = dedupeStrategyValues(rec.native_strategies);
    } else if (Array.isArray(rec.native_strategy_ids) && legacyStrategiesById) {
      const resolved: Strategy[] = [];
      for (const sid of rec.native_strategy_ids) {
        if (typeof sid === 'string') {
          const hit = legacyStrategiesById.get(sid);
          if (hit) resolved.push(hit);
        }
      }
      strategies = dedupeStrategyValues(resolved);
    }

    return normalizePortfolio({
      name: rec.name.trim(),
      slices,
      ...(strategies.length > 0 ? { strategies } : {}),
    });
  }

  const out: Portfolio[] = [];
  for (const rec of records) {
    const resolved = resolveLegacy(rec, new Set([rec.id]), 0);
    if (resolved) out.push(resolved);
  }
  return out;
}

export function loadPortfoliosWithMigration(
  storage?: Storage,
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): { portfolios: Portfolio[]; migrated: boolean } {
  const store = getStorage(storage);
  if (!store) return { portfolios: [], migrated: false };
  try {
    const raw = store.getItem(PORTFOLIOS_STORAGE_KEY);
    if (!raw) return { portfolios: [], migrated: false };
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return { portfolios: [], migrated: false };

    const bounded = parsed.slice(0, MAX_SAVED_PORTFOLIOS);
    const hasLegacy = bounded.some(
      (entry) =>
        entry !== null &&
        typeof entry === 'object' &&
        ('id' in entry || 'allocations' in entry || 'native_strategy_ids' in entry || 'native_strategies' in entry)
    );

    if (hasLegacy) {
      const legacyRecords = bounded.filter(isLegacyPortfolioRecord);
      const modernRecords = bounded
        .filter((e) => !isLegacyPortfolioRecord(e) && isValidPortfolio(e))
        .map((p) => normalizePortfolio(p as Portfolio));
      const migratedList = [
        ...migrateLegacyPortfolios(legacyRecords, legacyStrategiesById),
        ...modernRecords,
      ];
      return { portfolios: migratedList, migrated: true };
    }

    const portfolios = bounded.filter((e) => isValidPortfolio(e)).map((p) => normalizePortfolio(p));
    return { portfolios, migrated: false };
  } catch {
    return { portfolios: [], migrated: false };
  }
}

export function loadPortfolios(
  storage?: Storage,
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): Portfolio[] {
  return loadPortfoliosWithMigration(storage, legacyStrategiesById).portfolios;
}

export function persistPortfolios(items: readonly Portfolio[], storage?: Storage): void {
  const store = getStorage(storage);
  if (!store) return;
  try {
    store.setItem(PORTFOLIOS_STORAGE_KEY, JSON.stringify(items.slice(0, MAX_SAVED_PORTFOLIOS)));
  } catch {
    // Ignore storage quota or private-browsing errors so the backtest UI stays usable
  }
}

export function upsertPortfolio(
  existing: readonly Portfolio[],
  input: Portfolio
): { items: Portfolio[]; saved: Portfolio } {
  const clean = normalizePortfolio(input);
  const normalizedTarget = normalizeName(clean.name);
  const existingIdx = existing.findIndex((item) => normalizeName(item.name) === normalizedTarget);

  if (existingIdx >= 0) {
    const items = existing.map((item, idx) => (idx === existingIdx ? clean : item));
    return { items, saved: clean };
  }

  const items = [...existing, clean].slice(-MAX_SAVED_PORTFOLIOS);
  return { items, saved: clean };
}

export interface DedupePortfoliosResult {
  portfolios: Portfolio[];
  changed: boolean;
}

/**
 * Collapses duplicate portfolios that share the exact same `(slices, strategies)` content key.
 */
export function dedupePortfolios(existing: readonly Portfolio[]): DedupePortfoliosResult {
  const unique: Portfolio[] = [];
  const seen = new Set<string>();
  let changed = false;

  for (const portfolio of existing) {
    const clean = normalizePortfolio(portfolio);
    const key = portfolioKey(clean);
    if (seen.has(key)) {
      changed = true;
      continue;
    }
    seen.add(key);
    unique.push(clean);
  }

  return { portfolios: unique, changed };
}

export type SavePortfolioResult =
  | {
      ok: true;
      items: Portfolio[];
      saved: Portfolio;
      created: boolean;
      replacedKey: string | null;
    }
  | { ok: false; error: string };

/**
 * Saves an immutable `Portfolio` using `(name, slices, strategies)` uniqueness:
 * - Same name AND identical slices + strategies -> reuses existing (no duplicate).
 * - Same name AND different slices or strategies -> error requiring a distinct name.
 * - Different name AND identical slices + strategies -> error pointing to the existing portfolio.
 * - Different name AND same slices with DIFFERENT strategies -> allowed.
 * - When `editingKey` is given, replaces that entry immutably and cascades into any parent portfolios
 *   referencing it as a nested sub-portfolio.
 */
export function savePortfolioByAllocationKey(
  existing: readonly Portfolio[],
  input: Portfolio,
  editingKey?: string | null
): SavePortfolioResult {
  const clean = normalizePortfolio(input);
  const targetKey = portfolioKey(clean);

  const editIdx = editingKey ? existing.findIndex((p) => portfolioKey(p) === editingKey) : -1;
  if (editIdx >= 0 && editingKey) {
    const others = existing.filter((_, idx) => idx !== editIdx);
    const sameNameConflict = others.find(
      (p) => normalizeName(p.name) === normalizeName(clean.name)
    );
    if (sameNameConflict) {
      const sameSig = portfolioKey(sameNameConflict) === targetKey;
      return {
        ok: false,
        error: sameSig
          ? `An identical portfolio ("${sameNameConflict.name}") already exists with the same allocations and built-in strategies.`
          : `A portfolio named "${clean.name}" already exists with different allocations or built-in strategies. Choose a different name.`,
      };
    }

    const identicalOther = others.find((p) => portfolioKey(p) === targetKey);
    if (identicalOther) {
      return {
        ok: false,
        error: `An identical portfolio ("${identicalOther.name}") already exists with the same allocations and built-in strategies.`,
      };
    }

    const items = existing.map((item, idx) =>
      idx === editIdx ? clean : replacePortfolioInTree(item, editingKey, clean)
    );
    return { ok: true, items, saved: clean, created: false, replacedKey: editingKey };
  }

  const sameNameEntries = existing.filter(
    (p) => normalizeName(p.name) === normalizeName(clean.name)
  );
  if (sameNameEntries.length > 0) {
    const exactMatch = sameNameEntries.find((p) => portfolioKey(p) === targetKey);
    if (exactMatch) {
      return {
        ok: true,
        items: [...existing],
        saved: exactMatch,
        created: false,
        replacedKey: null,
      };
    }
    return {
      ok: false,
      error: `A portfolio named "${clean.name}" already exists with different allocations or built-in strategies. Choose a different name.`,
    };
  }

  const identicalExisting = existing.find((p) => portfolioKey(p) === targetKey);
  if (identicalExisting) {
    return {
      ok: false,
      error: `An identical portfolio ("${identicalExisting.name}") already exists with the same allocations and built-in strategies.`,
    };
  }

  const items = [...existing, clean].slice(-MAX_SAVED_PORTFOLIOS);
  return { ok: true, items, saved: clean, created: true, replacedKey: null };
}

export function removePortfolio(existing: readonly Portfolio[], targetKey: string): Portfolio[] {
  return existing.filter((item) => portfolioKey(item) !== targetKey);
}

function fnv1a64Hex(input: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input.charCodeAt(i);
    h1 ^= ch;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= ch ^ (i & 0xff);
    h2 = Math.imul(h2, 0x85ebca6b);
  }
  return `${(h1 >>> 0).toString(16).padStart(8, '0')}${(h2 >>> 0).toString(16).padStart(8, '0')}`;
}

export function backtestIdentityKey(
  item: Pick<
    Backtest,
    'portfolio' | 'overlay_strategies' | 'initial_capital' | 'risk_free_rate'
  >
): string {
  const overlays = item.overlay_strategies.map(strategyKey).sort().join(',');
  const rfKey =
    item.risk_free_rate.kind === 'historical'
      ? 'historical'
      : `fixed:${item.risk_free_rate.rate_pct}`;
  return [portfolioSignature(item.portfolio), overlays, item.initial_capital, rfKey].join('|');
}

/** Deterministic content-derived key (`bt-<hex>`) for an immutable `Backtest`. */
export function backtestKey(
  item: Pick<
    Backtest,
    'portfolio' | 'overlay_strategies' | 'initial_capital' | 'risk_free_rate'
  >
): string {
  return `bt-${fnv1a64Hex(backtestIdentityKey(item))}`;
}

export function upsertBacktest(
  existing: readonly Backtest[],
  input: Backtest
): { items: Backtest[]; backtest: Backtest } {
  const normalized: Backtest = {
    ...input,
    portfolio: normalizePortfolio(input.portfolio),
    overlay_strategies: dedupeStrategyValues(input.overlay_strategies),
    ...(input.benchmark_ticker !== undefined
      ? { benchmark_ticker: resolveBacktestBenchmarkTicker(input) }
      : {}),
  };
  const targetKey = backtestKey(normalized);
  const existingIdx = existing.findIndex((item) => backtestKey(item) === targetKey);

  if (existingIdx >= 0) {
    const items = existing.map((item, idx) => (idx === existingIdx ? normalized : item));
    return { items, backtest: normalized };
  }

  const items = [...existing, normalized].slice(-MAX_SAVED_BACKTESTS);
  return { items, backtest: normalized };
}

export function removeBacktest(existing: readonly Backtest[], targetKey: string): Backtest[] {
  return existing.filter((item) => backtestKey(item) !== targetKey);
}

export function removeBacktestsForPortfolio(
  existing: readonly Backtest[],
  targetPortfolioKey: string
): Backtest[] {
  return existing.filter((item) => portfolioKey(item.portfolio) !== targetPortfolioKey);
}

export function snapshotFromResponse(
  resp: BacktestResponse,
  displayName: string
): BacktestSnapshot {
  const allocSummary =
    displayName && displayName !== resp.portfolio.label ? `${resp.portfolio.label} · ` : '';
  const strategySuffix =
    resp.portfolio.strategies && resp.portfolio.strategies.length > 0
      ? resp.portfolio.strategies.join(' + ')
      : '';
  const subtitle =
    strategySuffix && resp.portfolio.rebalance_count > 0
      ? `${allocSummary}${strategySuffix} (${resp.portfolio.rebalance_count}x)`
      : strategySuffix
        ? `${allocSummary}${strategySuffix}`
        : `${allocSummary}Buy & Hold`;

  rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage);
  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    subtitle,
    expense_ratio_pct: resp.portfolio.expense_ratio_pct,
    risk_free_rate: resp.risk_free_rate,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    limiting_ticker: resp.limiting_ticker,
    ticker_coverage: resp.ticker_coverage,
    metrics: resp.portfolio.metrics,
    allocations: resp.portfolio.allocations,
    rebalance_count: resp.portfolio.rebalance_count,
    rebalance_events: resp.portfolio.rebalance_events,
    realized_gains: resp.portfolio.realized_gains,
    ...(resp.portfolio.tax_drag_summary
      ? { tax_drag_summary: resp.portfolio.tax_drag_summary }
      : {}),
    strategies: resp.portfolio.strategies,
    strategy_telemetry: resp.portfolio.strategy_telemetry,
    dca_summary: resp.dca_summary,
    points: resp.series.filter((pt) => Number.isFinite(pt.value) && Number.isFinite(pt.dd)),
  };
}

const KNOWN_BENCHMARK_META: Readonly<Record<string, { label: string; description: string }>> = {
  VT: {
    label: 'Global Stock Market',
    description: 'Vanguard Total World Stock ETF (VT)',
  },
  AOR: {
    label: 'AOR (60/40)',
    description: 'iShares Core Growth Allocation ETF (AOR)',
  },
  SPY: {
    label: 'S&P 500',
    description: 'SPDR S&P 500 ETF Trust (SPY)',
  },
  QQQ: {
    label: 'Nasdaq',
    description: 'Invesco QQQ Trust (QQQ)',
  },
};

/**
 * Converts a single-ticker buy-and-hold `BacktestResponse` into a single-entry `BenchmarksResponse`
 * so any user-chosen Yahoo ticker (`VT`, `SPY`, `VTI`, `GLD`, etc.) flows through the exact same
 * chart merging, rebasing, and comparison pipeline.
 */
export function buildBenchmarksResponseFromSingleBacktest(
  ticker: string,
  resp: BacktestResponse
): BenchmarksResponse {
  rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage);
  const cleanTicker = normalizeTickerSymbol(ticker);
  const coverageName = resp.ticker_coverage.find((c) => c.ticker === cleanTicker)?.name;
  const known = KNOWN_BENCHMARK_META[cleanTicker];
  const label = known ? known.label : formatTickerDisplay(cleanTicker, coverageName);
  const description =
    known?.description ?? coverageName ?? `${label} (100% Buy & Hold Benchmark)`;

  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    initial_capital: resp.initial_capital,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    risk_free_rate: resp.risk_free_rate,
    benchmarks: [
      {
        ticker: cleanTicker,
        label,
        description,
        start_date: resp.start_date,
        end_date: resp.end_date,
        same_window: true,
        expense_ratio_pct: resp.portfolio.expense_ratio_pct,
        metrics: resp.portfolio.metrics,
      },
    ],
    series: resp.series
      .filter((pt) => Number.isFinite(pt.value) && Number.isFinite(pt.dd))
      .map((pt) => ({
        date: pt.date,
        benchmarks: { [cleanTicker]: pt.value },
        benchmark_dds: { [cleanTicker]: pt.dd },
        ...(typeof pt.rf_pct === 'number' ? { rf_pct: pt.rf_pct } : {}),
        ...(typeof pt.div_yield === 'number' && pt.div_yield > 0
          ? { benchmark_divs: { [cleanTicker]: pt.div_yield } }
          : {}),
      })),
  };
}

/**
 * Combines one or more single-ticker `BenchmarksResponse` objects into a unified `BenchmarksResponse`,
 * deduplicating benchmark entries by ticker and unioning all trading dates chronologically.
 */
export function combineBenchmarksResponses(
  responses: readonly BenchmarksResponse[]
): BenchmarksResponse | null {
  if (responses.length === 0) return null;
  if (responses.length === 1) return responses[0];

  const seenTickers = new Set<string>();
  const mergedBenchmarks: BenchmarksResponse['benchmarks'] = [];
  const pointsByDate = new Map<
    string,
    {
      date: string;
      benchmarks: Record<string, number>;
      benchmark_dds: Record<string, number>;
      benchmark_divs?: Record<string, number>;
      rf_pct?: number;
    }
  >();

  let minStart = '';
  let maxEnd = '';

  for (const resp of responses) {
    const newTickers: string[] = [];
    for (const bench of resp.benchmarks) {
      const normalized = normalizeTickerSymbol(bench.ticker);
      if (seenTickers.has(normalized)) continue;
      seenTickers.add(normalized);
      newTickers.push(normalized);
      mergedBenchmarks.push({ ...bench, ticker: normalized });
    }
    if (newTickers.length === 0) continue;

    if (!minStart || (resp.start_date && resp.start_date < minStart)) {
      minStart = resp.start_date;
    }
    if (!maxEnd || (resp.end_date && resp.end_date > maxEnd)) {
      maxEnd = resp.end_date;
    }

    for (const pt of resp.series) {
      let existing = pointsByDate.get(pt.date);
      if (!existing) {
        existing = {
          date: pt.date,
          benchmarks: {},
          benchmark_dds: {},
          ...(typeof pt.rf_pct === 'number' ? { rf_pct: pt.rf_pct } : {}),
        };
        pointsByDate.set(pt.date, existing);
      } else if (existing.rf_pct === undefined && typeof pt.rf_pct === 'number') {
        existing.rf_pct = pt.rf_pct;
      }

      for (const ticker of newTickers) {
        const val = pt.benchmarks[ticker];
        if (typeof val === 'number' && Number.isFinite(val)) {
          existing.benchmarks[ticker] = val;
        }
        const dd = pt.benchmark_dds[ticker];
        if (typeof dd === 'number' && Number.isFinite(dd)) {
          existing.benchmark_dds[ticker] = dd;
        }
        const div = pt.benchmark_divs?.[ticker];
        if (typeof div === 'number' && div > 0) {
          existing.benchmark_divs ??= {};
          existing.benchmark_divs[ticker] = div;
        }
      }
    }
  }

  if (mergedBenchmarks.length === 0) return null;

  const sortedSeries = Array.from(pointsByDate.values()).sort((a, b) =>
    a.date < b.date ? -1 : a.date > b.date ? 1 : 0
  );
  const first = responses[0];
  return {
    start_date: sortedSeries[0]?.date ?? minStart,
    end_date: sortedSeries[sortedSeries.length - 1]?.date ?? maxEnd,
    initial_capital: first.initial_capital,
    risk_free_rate_pct: first.risk_free_rate_pct,
    risk_free_rate: first.risk_free_rate,
    benchmarks: mergedBenchmarks,
    series: sortedSeries,
  };
}

/**
 * Builds an empty base `CommonBacktestView` when no benchmark ticker is active on the graph,
 * letting `mergeBacktestsIntoView` plot only the user's backtests cleanly.
 */
export function buildEmptyBaseView(
  initialCapital = 10000,
  riskFreeRatePct = DEFAULT_RISK_FREE_RATE_PCT
): CommonBacktestView {
  return {
    start_date: '',
    end_date: '',
    years: 0,
    initial_capital: initialCapital,
    risk_free_rate_pct: riskFreeRatePct,
    entries: [],
    series: [],
  };
}

/**
 * Builds a clean benchmark-only `CommonBacktestView` directly from `BenchmarksResponse`
 * with no vestigial hidden `portfolio` slot.
 */
export function buildBaseViewFromBenchmarks(resp: BenchmarksResponse): CommonBacktestView {
  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    years: calendarYearsBetween(resp.start_date, resp.end_date),
    initial_capital: resp.initial_capital,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    entries: resp.benchmarks.map((b) => ({ kind: 'benchmark', ...b })),
    series: resp.series.map((pt) => ({ ...pt, rebalanced: false })),
  };
}

const MAX_TRAILING_CLOSED_MARKET_DAYS = 4;

function calendarDaysBetween(startDate: string, endDate: string): number {
  const startMs = Date.parse(`${startDate}T00:00:00Z`);
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return Number.POSITIVE_INFINITY;
  return Math.round((endMs - startMs) / 86_400_000);
}

/**
 * Forward-fills closed-market gaps (weekends & market holidays) for display-only chart points so
 * Mon–Fri ETF curves render smoothly alongside 7-day/week crypto curves without blinking out of
 * hover tooltips. Called strictly AFTER all performance metrics are computed on real trading days.
 */
function carryForwardClosedDays(
  series: readonly ChartPoint[],
  entries: readonly SeriesEntry[]
): ChartPoint[] {
  if (series.length === 0 || entries.length === 0) return [...series];

  const lastVal = new Map<string, number>();
  const lastDd = new Map<string, number>();
  const lastDca = new Map<string, number>();
  let lastNetInvested: number | undefined;

  return series.map((pt) => {
    for (const [key, val] of Object.entries(pt.benchmarks)) {
      if (typeof val === 'number' && Number.isFinite(val)) {
        lastVal.set(key, val);
      }
    }
    for (const [key, dd] of Object.entries(pt.benchmark_dds)) {
      if (typeof dd === 'number' && Number.isFinite(dd)) {
        lastDd.set(key, dd);
      }
    }
    if (pt.benchmarks_dca) {
      for (const [key, val] of Object.entries(pt.benchmarks_dca)) {
        if (typeof val === 'number' && Number.isFinite(val)) {
          lastDca.set(key, val);
        }
      }
    }
    if (typeof pt.net_invested === 'number' && Number.isFinite(pt.net_invested)) {
      lastNetInvested = pt.net_invested;
    }

    let nextBenchmarks: Record<string, number> | null = null;
    let nextBenchmarkDds: Record<string, number> | null = null;
    let nextBenchmarksDca: Record<string, number> | null = null;
    let anyActiveDca = false;

    for (const entry of entries) {
      const withinActiveRange =
        pt.date >= entry.start_date &&
        (pt.date <= entry.end_date ||
          calendarDaysBetween(entry.end_date, pt.date) <= MAX_TRAILING_CLOSED_MARKET_DAYS);
      if (!withinActiveRange) continue;

      const key = entry.ticker;
      if (pt.benchmarks[key] === undefined) {
        const carriedVal = lastVal.get(key);
        if (carriedVal !== undefined) {
          if (nextBenchmarks === null) nextBenchmarks = { ...pt.benchmarks };
          nextBenchmarks[key] = carriedVal;
        }
      }
      if (pt.benchmark_dds[key] === undefined) {
        const carriedDd = lastDd.get(key);
        if (carriedDd !== undefined) {
          if (nextBenchmarkDds === null) nextBenchmarkDds = { ...pt.benchmark_dds };
          nextBenchmarkDds[key] = carriedDd;
        }
      }
      if (lastDca.has(key)) {
        anyActiveDca = true;
        if (pt.benchmarks_dca?.[key] === undefined) {
          const carriedDca = lastDca.get(key);
          if (carriedDca !== undefined) {
            if (nextBenchmarksDca === null) {
              nextBenchmarksDca = pt.benchmarks_dca ? { ...pt.benchmarks_dca } : {};
            }
            nextBenchmarksDca[key] = carriedDca;
          }
        }
      }
    }

    const carriedNetInvested =
      pt.net_invested === undefined && anyActiveDca ? lastNetInvested : undefined;

    if (
      nextBenchmarks === null &&
      nextBenchmarkDds === null &&
      nextBenchmarksDca === null &&
      carriedNetInvested === undefined
    ) {
      return pt;
    }

    return {
      ...pt,
      ...(nextBenchmarks !== null ? { benchmarks: nextBenchmarks } : {}),
      ...(nextBenchmarkDds !== null ? { benchmark_dds: nextBenchmarkDds } : {}),
      ...(nextBenchmarksDca !== null ? { benchmarks_dca: nextBenchmarksDca } : {}),
      ...(carriedNetInvested !== undefined ? { net_invested: carriedNetInvested } : {}),
    };
  });
}

function calendarYearsBetween(startDate: string, endDate: string): number {
  const startMs = Date.parse(`${startDate}T00:00:00Z`);
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return 1 / 365.25;
  const days = Math.max(1, Math.round((endMs - startMs) / 86_400_000));
  return days / 365.25;
}

function computeMetricsFromValues(
  dates: readonly string[],
  values: readonly number[],
  fallbackRiskFreeRatePct: number,
  dailyRfPcts?: readonly (number | undefined)[],
  dailyDivYields?: readonly (number | undefined)[]
): { metrics: PerformanceMetrics; drawdowns: number[] } | null {
  if (dates.length < 2 || values.length !== dates.length) return null;
  const startVal = values[0];
  const endVal = values[values.length - 1];
  if (!Number.isFinite(startVal) || startVal <= 0 || !Number.isFinite(endVal)) return null;

  const startDate = dates[0];
  const endDate = dates[dates.length - 1];
  const totalReturn = endVal / startVal - 1;
  const years = calendarYearsBetween(startDate, endDate);
  const cagr = endVal > 0 ? (endVal / startVal) ** (1 / years) - 1 : -1;

  const dailyReturns: number[] = [];
  const excessReturns: number[] = [];
  let bestDay = -Infinity;
  let worstDay = Infinity;
  for (let i = 1; i < values.length; i++) {
    const r = values[i] / values[i - 1] - 1;
    const rawRf = dailyRfPcts?.[i - 1];
    const rfPct = typeof rawRf === 'number' && Number.isFinite(rawRf) ? rawRf : fallbackRiskFreeRatePct;
    const rfDaily = rfPct / 100 / 252;
    if (r > bestDay) bestDay = r;
    if (r < worstDay) worstDay = r;
    dailyReturns.push(r);
    excessReturns.push(r - rfDaily);
  }

  const n = dailyReturns.length;
  const meanDaily = dailyReturns.reduce((acc, r) => acc + r, 0) / n;
  const variance =
    n > 1
      ? dailyReturns.reduce((acc, r) => acc + (r - meanDaily) ** 2, 0) / (n - 1)
      : 0;
  const dailyStd = Math.sqrt(variance);
  const annualizedVolatility = dailyStd * Math.sqrt(252);

  const meanExcess = excessReturns.reduce((acc, e) => acc + e, 0) / n;
  const excessVariance =
    n > 1
      ? excessReturns.reduce((acc, e) => acc + (e - meanExcess) ** 2, 0) / (n - 1)
      : 0;
  const excessStd = Math.sqrt(excessVariance);
  const sharpeRatio = excessStd > 1e-12 ? (meanExcess / excessStd) * Math.sqrt(252) : 0;

  let peakVal = startVal;
  let peakDate = startDate;
  let maxDd = 0;
  let maxDdPeakDate = startDate;
  let maxDdTroughDate = startDate;
  const drawdowns: number[] = [];

  for (let i = 0; i < values.length; i++) {
    const val = values[i];
    if (val > peakVal) {
      peakVal = val;
      peakDate = dates[i];
    }
    const dd = val / peakVal - 1;
    drawdowns.push(dd);
    if (dd < maxDd) {
      maxDd = dd;
      maxDdPeakDate = peakDate;
      maxDdTroughDate = dates[i];
    }
  }

  let totalDivYield = 0;
  if (dailyDivYields) {
    for (let i = 1; i < values.length; i++) {
      const y = dailyDivYields[i];
      if (typeof y === 'number' && Number.isFinite(y) && y > 0) {
        totalDivYield += y;
      }
    }
  }
  const dividendYield = totalDivYield / years;

  return {
    metrics: {
      cagr,
      annualized_volatility: annualizedVolatility,
      dividend_yield: dividendYield,
      max_drawdown: maxDd,
      max_drawdown_peak_date: maxDdPeakDate,
      max_drawdown_trough_date: maxDdTroughDate,
      sharpe_ratio: sharpeRatio,
      total_return: totalReturn,
      final_value: endVal,
      best_day: bestDay,
      worst_day: worstDay,
    },
    drawdowns,
  };
}

function computeXirr(
  cashflows: ReadonlyArray<readonly [string, number]>,
  endDate: string,
  endingValue: number
): number | null {
  if (cashflows.length === 0 || !Number.isFinite(endingValue) || endingValue < 0) {
    return null;
  }
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(endMs)) return null;

  const terms: Array<readonly [number, number]> = [];
  for (const [dateStr, flow] of cashflows) {
    if (!Number.isFinite(flow) || Math.abs(flow) <= 1e-12) continue;
    const ms = Date.parse(`${dateStr}T00:00:00Z`);
    if (!Number.isFinite(ms)) return null;
    const tau = Math.max(0, Math.round((endMs - ms) / 86_400_000)) / 365.25;
    terms.push([tau, flow]);
  }
  if (terms.length === 0 || terms.every(([tau]) => tau <= 0)) {
    return 0;
  }

  const evalFn = (r: number): readonly [number, number] => {
    const base = 1 + r;
    let f = -endingValue;
    let df = 0;
    for (const [tau, flow] of terms) {
      const pow = base ** tau;
      f += flow * pow;
      if (tau > 0) {
        df += flow * tau * base ** (tau - 1);
      }
    }
    return [f, df];
  };

  const grid = [
    -0.999, -0.95, -0.8, -0.5, -0.25, -0.1, 0.0, 0.05, 0.1, 0.2, 0.35, 0.5, 1.0, 2.0, 5.0, 10.0,
    50.0,
  ];
  let lo = grid[0];
  let hi = grid[1];
  let [prevF] = evalFn(grid[0]);
  if (Math.abs(prevF) <= 1e-9) return grid[0];
  let fLo = prevF;
  let foundBracket = false;

  for (let i = 1; i < grid.length; i++) {
    const r = grid[i];
    const [f] = evalFn(r);
    if (Math.abs(f) <= 1e-9) return r;
    if (Number.isFinite(prevF) && Number.isFinite(f) && Math.sign(prevF) !== Math.sign(f)) {
      lo = grid[i - 1];
      hi = r;
      fLo = prevF;
      foundBracket = true;
      break;
    }
    prevF = f;
  }
  if (!foundBracket) return null;

  let r = 0.5 * (lo + hi);
  const tol = 1e-7 * Math.max(endingValue, 1);
  for (let iter = 0; iter < 80; iter++) {
    const [f, df] = evalFn(r);
    if (!Number.isFinite(f)) {
      r = 0.5 * (lo + hi);
      continue;
    }
    if (Math.abs(f) <= tol || hi - lo <= 1e-10) {
      return r;
    }
    if (Math.sign(f) === Math.sign(fLo)) {
      lo = r;
      fLo = f;
    } else {
      hi = r;
    }
    const newton =
      Number.isFinite(df) && Math.abs(df) > 1e-12
        ? (() => {
            const cand = r - f / df;
            return cand > lo && cand < hi ? cand : null;
          })()
        : null;
    r = newton ?? 0.5 * (lo + hi);
  }
  return r;
}

function computeMoneyWeightedMetricsFromDcaPoints(
  dates: readonly string[],
  twrValues: readonly number[],
  dcaValues: readonly number[],
  netInvestedValues: readonly (number | undefined)[],
  fallbackRiskFreeRatePct: number,
  dailyRfPcts?: readonly (number | undefined)[],
  dailyDivYields?: readonly (number | undefined)[]
): { metrics: PerformanceMetrics; drawdowns: number[] } | null {
  if (
    dates.length < 2 ||
    twrValues.length !== dates.length ||
    dcaValues.length !== dates.length
  ) {
    return null;
  }
  const startDca = dcaValues[0];
  const endDca = dcaValues[dcaValues.length - 1];
  if (!Number.isFinite(startDca) || startDca <= 0 || !Number.isFinite(endDca)) {
    return null;
  }

  // Dollar-balance peak-to-trough drawdown series
  let peakVal = startDca;
  let peakDate = dates[0];
  let maxDd = 0;
  let maxDdPeakDate = dates[0];
  let maxDdTroughDate = dates[0];
  const drawdowns: number[] = [];

  for (let i = 0; i < dcaValues.length; i++) {
    const val = dcaValues[i];
    if (val > peakVal) {
      peakVal = val;
      peakDate = dates[i];
    }
    const dd = peakVal > 1e-12 ? val / peakVal - 1 : 0;
    drawdowns.push(dd);
    if (dd < maxDd) {
      maxDd = dd;
      maxDdPeakDate = peakDate;
      maxDdTroughDate = dates[i];
    }
  }

  // Dated external cashflows over [dates[0], dates[last]]
  const cashflows: Array<readonly [string, number]> = [[dates[0], startDca]];
  let periodNetFlows = 0;
  for (let i = 1; i < dates.length; i++) {
    const prevNet = netInvestedValues[i - 1];
    const currNet = netInvestedValues[i];
    if (
      typeof prevNet === 'number' &&
      typeof currNet === 'number' &&
      Number.isFinite(prevNet) &&
      Number.isFinite(currNet)
    ) {
      const cf = currNet - prevNet;
      if (Math.abs(cf) > 1e-9) {
        cashflows.push([dates[i], cf]);
        periodNetFlows += cf;
      }
    }
  }

  const twrComputed = computeMetricsFromValues(
    dates,
    twrValues,
    fallbackRiskFreeRatePct,
    dailyRfPcts,
    dailyDivYields
  );
  if (!twrComputed) return null;
  const twr = twrComputed.metrics;

  const endDate = dates[dates.length - 1];
  const xirr = computeXirr(cashflows, endDate, endDca) ?? twr.cagr;
  const sharpeRatio =
    twr.annualized_volatility > 1e-12 && Number.isFinite(xirr)
      ? twr.sharpe_ratio + (xirr - twr.cagr) / twr.annualized_volatility
      : twr.sharpe_ratio;

  const periodCapitalBase = startDca + periodNetFlows;
  const totalReturn =
    periodCapitalBase > 1e-6 ? (endDca - periodCapitalBase) / periodCapitalBase : 0;

  return {
    metrics: {
      cagr: xirr,
      annualized_volatility: twr.annualized_volatility,
      dividend_yield: twr.dividend_yield ?? 0,
      max_drawdown: maxDd,
      max_drawdown_peak_date: maxDdPeakDate,
      max_drawdown_trough_date: maxDdTroughDate,
      sharpe_ratio: sharpeRatio,
      total_return: totalReturn,
      final_value: endDca,
      best_day: twr.best_day,
      worst_day: twr.worst_day,
    },
    drawdowns,
  };
}

/**
 * Merges `Backtest` snapshots directly into the chart/table `CommonBacktestView`, rebasing
 * benchmarks and custom backtests onto the active common or date-filtered window.
 */
export function mergeBacktestsIntoView(
  baseView: CommonBacktestView,
  backtests: readonly Backtest[],
  snapshots: Record<string, BacktestSnapshot>,
  options: MergeViewOptions = {}
): CommonBacktestView {
  const usedColors = new Set<string>(
    Object.values(BENCHMARK_SERIES_COLORS).map((hex) => hex.toLowerCase())
  );
  const hydrated: Array<{
    key: string;
    bt: Backtest;
    snap: BacktestSnapshot;
    color: string;
  }> = [];

  for (const bt of backtests) {
    const key = backtestKey(bt);
    const snap = snapshots[key];
    if (!snap) continue;
    const color = pickPortfolioSeriesColor(hydrated.length, usedColors);
    usedColors.add(color.toLowerCase());
    hydrated.push({ key, bt, snap, color });
  }

  const hidden = options.hidden ?? {};
  const alignToCommonWindow = options.alignToCommonWindow ?? false;
  const useMoneyWeighted = options.dcaMode === 'dollar';
  const reqStart =
    options.dateRange?.startDate && ISO_DATE_PATTERN.test(options.dateRange.startDate)
      ? options.dateRange.startDate
      : null;
  const reqEnd =
    options.dateRange?.endDate && ISO_DATE_PATTERN.test(options.dateRange.endDate)
      ? options.dateRange.endDate
      : null;

  // Build point lookups for hydrated backtests
  const backtestPointMaps = new Map<string, Map<string, BacktestPoint>>();
  for (const { key, snap } of hydrated) {
    const byDate = new Map<string, BacktestPoint>();
    for (const pt of snap.points) {
      byDate.set(pt.date, pt);
    }
    backtestPointMaps.set(key, byDate);
  }

  // Build master timeline covering baseView.series plus any dates unique to hydrated backtests
  let masterSeries = baseView.series;
  if (hydrated.length > 0) {
    const existingDates = new Set(baseView.series.map((pt) => pt.date));
    const extraByDate = new Map<string, number | undefined>();
    for (const { snap } of hydrated) {
      for (const pt of snap.points) {
        if (!existingDates.has(pt.date) && !extraByDate.has(pt.date)) {
          extraByDate.set(pt.date, pt.rf_pct);
        }
      }
    }
    if (extraByDate.size > 0) {
      const extras = Array.from(extraByDate.entries()).map(([date, rfPct]) => ({
        date,
        benchmarks: {},
        benchmark_dds: {},
        rebalanced: false,
        ...(typeof rfPct === 'number' ? { rf_pct: rfPct } : {}),
      }));
      masterSeries = [...baseView.series, ...extras].sort((a, b) =>
        a.date < b.date ? -1 : a.date > b.date ? 1 : 0
      );
    }
  }

  // Determine the visible date bounds across visible benchmarks and custom backtests
  const visibleBounds: Array<{ start: string; end: string }> = [];
  for (const entry of baseView.entries) {
    if (!hidden[entry.ticker]) {
      visibleBounds.push({ start: entry.start_date, end: entry.end_date });
    }
  }
  for (const { key, snap } of hydrated) {
    if (!hidden[key]) {
      visibleBounds.push({ start: snap.start_date, end: snap.end_date });
    }
  }

  const masterStart = masterSeries[0]?.date ?? baseView.start_date;
  const masterEnd = masterSeries[masterSeries.length - 1]?.date ?? baseView.end_date;

  let baseEffectiveStart = masterStart;
  let baseEffectiveEnd = masterEnd;

  if (visibleBounds.length > 0) {
    if (alignToCommonWindow) {
      let latestStart = visibleBounds[0].start;
      let earliestEnd = visibleBounds[0].end;
      for (let i = 1; i < visibleBounds.length; i++) {
        if (visibleBounds[i].start > latestStart) latestStart = visibleBounds[i].start;
        if (visibleBounds[i].end < earliestEnd) earliestEnd = visibleBounds[i].end;
      }
      if (latestStart <= earliestEnd) {
        baseEffectiveStart = latestStart;
        baseEffectiveEnd = earliestEnd;
      }
    } else {
      let earliestStart = visibleBounds[0].start;
      let latestEnd = visibleBounds[0].end;
      for (let i = 1; i < visibleBounds.length; i++) {
        if (visibleBounds[i].start < earliestStart) earliestStart = visibleBounds[i].start;
        if (visibleBounds[i].end > latestEnd) latestEnd = visibleBounds[i].end;
      }
      baseEffectiveStart = earliestStart;
      baseEffectiveEnd = latestEnd;
    }
  }

  let effectiveStart = baseEffectiveStart;
  let effectiveEnd = baseEffectiveEnd;
  if (reqStart && reqStart > effectiveStart) {
    effectiveStart = reqStart;
  }
  if (reqEnd && reqEnd < effectiveEnd) {
    effectiveEnd = reqEnd;
  }

  const filterSeries = (start: string, end: string) =>
    masterSeries.filter((pt) => pt.date >= start && pt.date <= end);

  let activeSeries = filterSeries(effectiveStart, effectiveEnd);
  if (activeSeries.length < 2) {
    activeSeries = filterSeries(baseEffectiveStart, baseEffectiveEnd);
  }
  if (activeSeries.length < 2) {
    activeSeries = masterSeries;
  }

  const activeStart = activeSeries[0]?.date ?? baseView.start_date;
  const activeEnd = activeSeries[activeSeries.length - 1]?.date ?? baseView.end_date;
  const windowChanged =
    activeStart !== baseView.start_date || activeEnd !== baseView.end_date;

  // Rebase built-in benchmarks whenever their active slice differs from their full-history window
  const builtInScales = new Map<string, number>();
  const rebasedBuiltInMetrics = new Map<
    string,
    { metrics: PerformanceMetrics; ddByDate: Map<string, number>; start: string; end: string }
  >();
  for (const bench of baseView.entries) {
    const dates: string[] = [];
    const rawValues: number[] = [];
    const rfPcts: Array<number | undefined> = [];
    const divYields: Array<number | undefined> = [];
    for (const pt of activeSeries) {
      const raw = pt.benchmarks?.[bench.ticker];
      if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) {
        dates.push(pt.date);
        rawValues.push(raw);
        rfPcts.push(pt.rf_pct);
        divYields.push(pt.benchmark_divs?.[bench.ticker]);
      }
    }
    const benchNeedsRebase =
      dates.length >= 2 &&
      (dates[0] !== bench.start_date || dates[dates.length - 1] !== bench.end_date);
    const scale = benchNeedsRebase && rawValues[0] > 0 ? baseView.initial_capital / rawValues[0] : 1;
    builtInScales.set(bench.ticker, scale);

    if (benchNeedsRebase) {
      const values = rawValues.map((v) => v * scale);
      const computed = computeMetricsFromValues(
        dates,
        values,
        baseView.risk_free_rate_pct,
        rfPcts,
        divYields
      );
      if (computed) {
        const ddByDate = new Map<string, number>();
        for (let i = 0; i < dates.length; i++) {
          ddByDate.set(dates[i], computed.drawdowns[i]);
        }
        rebasedBuiltInMetrics.set(bench.ticker, {
          metrics: computed.metrics,
          ddByDate,
          start: dates[0],
          end: dates[dates.length - 1],
        });
      }
    }
  }

  const backtestScales = new Map<string, number>();
  for (const { key } of hydrated) {
    const byDate = backtestPointMaps.get(key);
    let firstVal: number | null = null;
    if (byDate) {
      for (const pt of activeSeries) {
        const hit = byDate.get(pt.date);
        if (hit && hit.value > 0) {
          firstVal = hit.value;
          break;
        }
      }
    }
    backtestScales.set(key, firstVal ? baseView.initial_capital / firstVal : 1);
  }

  const rebasedBacktestMetrics = new Map<
    string,
    { metrics: PerformanceMetrics; ddByDate: Map<string, number>; start: string; end: string }
  >();
  for (const { key, snap } of hydrated) {
    const byDate = backtestPointMaps.get(key);
    if (!byDate) continue;
    const scale = backtestScales.get(key) ?? 1;
    const dates: string[] = [];
    const values: number[] = [];
    const dcaValues: number[] = [];
    const netInvestedValues: Array<number | undefined> = [];
    const rfPcts: Array<number | undefined> = [];
    const divYields: Array<number | undefined> = [];
    let allHaveDca = true;
    for (const pt of activeSeries) {
      const hit = byDate.get(pt.date);
      if (hit && hit.value > 0) {
        dates.push(pt.date);
        values.push(hit.value * scale);
        rfPcts.push(hit.rf_pct ?? pt.rf_pct);
        divYields.push(hit.div_yield);
        if (typeof hit.dca_value === 'number' && Number.isFinite(hit.dca_value)) {
          dcaValues.push(hit.dca_value);
          netInvestedValues.push(hit.net_invested);
        } else {
          allHaveDca = false;
        }
      }
    }
    const needsRecompute =
      dates.length >= 2 &&
      (dates[0] !== snap.start_date || dates[dates.length - 1] !== snap.end_date);
    if (needsRecompute) {
      const computed =
        useMoneyWeighted && allHaveDca && dcaValues.length === dates.length
          ? computeMoneyWeightedMetricsFromDcaPoints(
              dates,
              values,
              dcaValues,
              netInvestedValues,
              snap.risk_free_rate_pct,
              rfPcts,
              divYields
            )
          : computeMetricsFromValues(dates, values, snap.risk_free_rate_pct, rfPcts, divYields);
      if (computed) {
        const ddByDate = new Map<string, number>();
        for (let i = 0; i < dates.length; i++) {
          ddByDate.set(dates[i], computed.drawdowns[i]);
        }
        rebasedBacktestMetrics.set(key, {
          metrics: computed.metrics,
          ddByDate,
          start: dates[0],
          end: dates[dates.length - 1],
        });
      }
    }
  }

  const mergedSeries = activeSeries.map((chartPt) => {
    const nextBenchmarks: Record<string, number> = {};
    const nextBenchmarkDds: Record<string, number> = {};
    const nextBenchmarksDca: Record<string, number> = chartPt.benchmarks_dca
      ? { ...chartPt.benchmarks_dca }
      : {};
    let nextNetInvested = chartPt.net_invested;

    for (const [key, rawVal] of Object.entries(chartPt.benchmarks ?? {})) {
      const scale = builtInScales.get(key) ?? 1;
      nextBenchmarks[key] = rawVal * scale;
      const rebasedDd = rebasedBuiltInMetrics.get(key)?.ddByDate.get(chartPt.date);
      nextBenchmarkDds[key] = rebasedDd ?? chartPt.benchmark_dds?.[key] ?? 0;
    }

    for (const { key } of hydrated) {
      const hit = backtestPointMaps.get(key)?.get(chartPt.date);
      if (!hit) continue;
      const scale = backtestScales.get(key) ?? 1;
      nextBenchmarks[key] = hit.value * scale;
      const rebasedDd = rebasedBacktestMetrics.get(key)?.ddByDate.get(chartPt.date);
      const dcaDd = useMoneyWeighted && !rebasedDd ? hit.dca_dd : undefined;
      nextBenchmarkDds[key] = typeof dcaDd === 'number' ? dcaDd : (rebasedDd ?? hit.dd);
      if (typeof hit.dca_value === 'number') {
        nextBenchmarksDca[key] = hit.dca_value;
      }
      if (
        nextNetInvested === undefined &&
        !hidden[key] &&
        typeof hit.net_invested === 'number'
      ) {
        nextNetInvested = hit.net_invested;
      }
    }

    return {
      ...chartPt,
      benchmarks: nextBenchmarks,
      benchmark_dds: nextBenchmarkDds,
      ...(Object.keys(nextBenchmarksDca).length > 0 ? { benchmarks_dca: nextBenchmarksDca } : {}),
      ...(nextNetInvested !== undefined ? { net_invested: nextNetInvested } : {}),
    };
  });

  const customBacktests: SeriesEntry[] = hydrated.map(({ key, bt, snap, color }) => {
    const rebased = rebasedBacktestMetrics.get(key);
    const bStart = rebased?.start ?? snap.start_date;
    const bEnd = rebased?.end ?? snap.end_date;
    const moneyWeighted =
      useMoneyWeighted && !rebased ? snap.dca_summary?.money_weighted_metrics : undefined;
    const filteredEvents = rebased
      ? snap.rebalance_events.filter((e) => e.date >= bStart && e.date <= bEnd)
      : snap.rebalance_events;
    const filteredRealizedGains = snap.realized_gains
      ? rebased
        ? snap.realized_gains.filter((g) => g.date >= bStart && g.date <= bEnd)
        : snap.realized_gains
      : undefined;
    const filteredTelemetry = (() => {
      const raw = snap.strategy_telemetry;
      if (!raw || raw.length === 0) return undefined;
      if (!rebased) return raw;
      const inRange = raw.filter((pt) => pt.date >= bStart && pt.date <= bEnd);
      if (inRange.length === 0 || inRange[0].date > bStart) {
        let anchor: StrategyTelemetryPoint | undefined;
        for (const pt of raw) {
          if (pt.date <= bStart) anchor = pt;
          else break;
        }
        if (anchor) {
          return [{ ...anchor, date: bStart }, ...inRange];
        }
      }
      return inRange;
    })();
    return {
      kind: 'backtest',
      ticker: key,
      label: options.resolveBacktestLabel ? options.resolveBacktestLabel(bt) : bt.portfolio.name,
      description: snap.subtitle,
      start_date: bStart,
      end_date: bEnd,
      same_window: bStart === activeStart && bEnd === activeEnd,
      expense_ratio_pct: snap.expense_ratio_pct,
      metrics: moneyWeighted ?? rebased?.metrics ?? snap.metrics,
      allocations: snap.allocations,
      rebalance_count: rebased ? filteredEvents.length : snap.rebalance_count,
      rebalance_events: filteredEvents,
      ...(filteredRealizedGains && filteredRealizedGains.length > 0
        ? { realized_gains: filteredRealizedGains }
        : {}),
      ...(snap.tax_drag_summary ? { tax_drag_summary: snap.tax_drag_summary } : {}),
      ...(snap.strategies && snap.strategies.length > 0 ? { strategies: snap.strategies } : {}),
      ...(filteredTelemetry && filteredTelemetry.length > 0
        ? { strategy_telemetry: filteredTelemetry }
        : {}),
      color,
    };
  });

  const updatedBuiltIns: SeriesEntry[] = baseView.entries.map((entry) => {
    const rebased = rebasedBuiltInMetrics.get(entry.ticker);
    if (!rebased) {
      return {
        ...entry,
        same_window: entry.start_date === activeStart && entry.end_date === activeEnd,
      };
    }
    return {
      ...entry,
      start_date: rebased.start,
      end_date: rebased.end,
      same_window: rebased.start === activeStart && rebased.end === activeEnd,
      metrics: rebased.metrics,
    };
  });

  const allEntries: SeriesEntry[] = [...customBacktests, ...updatedBuiltIns];
  const displaySeries = carryForwardClosedDays(mergedSeries, allEntries);

  return {
    ...baseView,
    start_date: activeStart,
    end_date: activeEnd,
    years:
      windowChanged || baseView.years <= 0
        ? calendarYearsBetween(activeStart, activeEnd)
        : baseView.years,
    entries: allEntries,
    series: displaySeries,
  };
}
