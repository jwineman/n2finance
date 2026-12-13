import type {
  AllocationInput,
  BacktestPoint,
  DailyRealizedGains,
  DcaSummary,
  PerformanceMetrics,
  Portfolio,
  PriceFeedRule,
  RebalanceEvent,
  RiskFreeRate,
  Strategy,
  StrategyMeta,
  StrategyTelemetryPoint,
  TaxDragSummary,
  TickerCoverage,
} from '../../types';
import { normalizeTickerSymbol } from '../tickerSymbol';
import {
  formatPortfolioDisplayName,
  normalizePortfolio,
  portfolioKey,
  portfolioSignature,
} from './portfolio';
import { priceFeedOverridesSignature } from './priceFeed';
import { dedupeStrategyValues, strategyKey } from './strategy';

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
  strategy_metadata?: StrategyMeta[];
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

/** Resolves a backtest's normalized benchmark ticker, defaulting to `'VT'`. */
export function resolveBacktestBenchmarkTicker(
  backtest: Pick<Backtest, 'benchmark_ticker'>
): string {
  const clean = normalizeTickerSymbol(backtest.benchmark_ticker ?? '');
  return clean.length > 0 ? clean : DEFAULT_BACKTEST_BENCHMARK;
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

/**
 * Compiles a `Backtest` into a single `Portfolio` tree for the Rust engine.
 */
export function compileBacktestToPortfolioSpec(
  backtest: Pick<Backtest, 'portfolio' | 'overlay_strategies'>
): Portfolio {
  const cleanRoot = normalizePortfolio(backtest.portfolio);
  const combined = dedupeStrategyValues([
    ...(cleanRoot.strategies ?? []),
    ...(backtest.overlay_strategies ?? []),
  ]);
  return {
    name: cleanRoot.name,
    slices: cleanRoot.slices,
    ...(combined.length > 0 ? { strategies: combined } : {}),
  };
}

/**
 * Formats a Backtest's display name as `PORTFOLIO_NAME` + short tags for **overlay strategies only**.
 */
export function formatBacktestDisplayName(
  portfolioName: string,
  overlayStrategies: readonly Strategy[]
): string {
  return formatPortfolioDisplayName(portfolioName, overlayStrategies);
}

export function formatBacktestLabel(
  backtest: Pick<Backtest, 'portfolio' | 'overlay_strategies'>
): string {
  return formatBacktestDisplayName(backtest.portfolio.name, backtest.overlay_strategies);
}

function stripPortfolioSpecNames(spec: Portfolio): unknown {
  return {
    slices: spec.slices.map((slice) =>
      slice.kind === 'ticker'
        ? { k: 't', s: normalizeTickerSymbol(slice.symbol), w: Math.round(slice.weight * 1e6) / 1e6 }
        : {
            k: 'p',
            w: Math.round(slice.weight * 1e6) / 1e6,
            p: stripPortfolioSpecNames(slice.portfolio),
          }
    ),
    strategies: (spec.strategies ?? []).map((strat) => {
      const { name: _ignored, ...rest } = strat;
      return rest;
    }),
  };
}

/**
 * Computes a deterministic cache key for a compiled backtest simulation.
 */
export function computeBacktestSpecKey(
  compiledSpec: Portfolio,
  params: {
    initial_capital: number;
    risk_free_rate: RiskFreeRate;
    price_feeds?: Readonly<Record<string, PriceFeedRule>>;
  }
): string {
  const feedsSig = params.price_feeds ? priceFeedOverridesSignature(params.price_feeds) : '';
  return JSON.stringify({
    spec: stripPortfolioSpecNames(compiledSpec),
    c: params.initial_capital,
    rf: params.risk_free_rate,
    ...(feedsSig ? { pf: feedsSig } : {}),
  });
}
