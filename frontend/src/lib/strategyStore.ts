import type {
  AllocationInput,
  BorrowRate,
  CashFlowDirection,
  DcaFrequency,
  LeverageCheckFreq,
  LeverageMode,
  Portfolio,
  PortfolioSlice,
  RebalanceCadence,
  RebalanceSchedule,
  RiskFreeRate,
  Strategy,
  TrendRebalanceFreq,
  VolTargetMode,
} from '../types';
import {
  savePortfolioByAllocationKey,
  upsertPortfolio,
  type Backtest,
} from './portfolioStore';

export type { Portfolio, PortfolioSlice, Strategy };

export const STRATEGIES_STORAGE_KEY = 'portfolio-backtester:saved-strategies:v1';
export const MAX_SAVED_STRATEGIES = 20;
const MAX_RESOLVE_DEPTH = 8;

function getStorage(storage?: Storage): Storage | null {
  if (storage) return storage;
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export const DEFAULT_BORROW_SPREAD_PCT = 1.5;

const VALID_TREND_FREQS = new Set<TrendRebalanceFreq>(['daily', 'weekly', 'monthly']);
const VALID_LEVERAGE_FREQS = new Set<LeverageCheckFreq>([
  'daily',
  'weekly',
  'monthly',
  'quarterly',
]);
const VALID_DCA_DIRECTIONS = new Set<CashFlowDirection>(['contribute', 'withdraw']);
const VALID_DCA_FREQS = new Set<DcaFrequency>(['weekly', 'biweekly', 'monthly', 'quarterly']);
const VALID_REBALANCE_CADENCES = new Set<RebalanceCadence>([
  'daily',
  'monthly',
  'quarterly',
  'yearly',
]);
const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

function parseBorrowRate(raw: unknown): BorrowRate | null {
  if (raw === undefined) {
    return { kind: 'risk_free_plus_spread', spread_pct: DEFAULT_BORROW_SPREAD_PCT };
  }
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  if (
    obj.kind === 'risk_free_plus_spread' &&
    typeof obj.spread_pct === 'number' &&
    Number.isFinite(obj.spread_pct) &&
    obj.spread_pct >= 0 &&
    obj.spread_pct <= 50
  ) {
    return { kind: 'risk_free_plus_spread', spread_pct: obj.spread_pct };
  }
  if (
    obj.kind === 'fixed' &&
    typeof obj.rate_pct === 'number' &&
    Number.isFinite(obj.rate_pct) &&
    obj.rate_pct >= 0 &&
    obj.rate_pct <= 50
  ) {
    return { kind: 'fixed', rate_pct: obj.rate_pct };
  }
  return null;
}

function parseLeverageMode(raw: unknown): LeverageMode | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  if (
    obj.mode === 'fixed_ratio' &&
    typeof obj.target_leverage === 'number' &&
    Number.isFinite(obj.target_leverage) &&
    obj.target_leverage >= 1 &&
    obj.target_leverage <= 5 &&
    typeof obj.check_frequency === 'string' &&
    VALID_LEVERAGE_FREQS.has(obj.check_frequency as LeverageCheckFreq)
  ) {
    return {
      mode: 'fixed_ratio',
      target_leverage: obj.target_leverage,
      check_frequency: obj.check_frequency as LeverageCheckFreq,
    };
  }
  if (
    obj.mode === 'fixed_debt' &&
    typeof obj.debt_amount === 'number' &&
    Number.isFinite(obj.debt_amount) &&
    obj.debt_amount > 0 &&
    obj.debt_amount <= 1e9 &&
    typeof obj.check_frequency === 'string' &&
    VALID_LEVERAGE_FREQS.has(obj.check_frequency as LeverageCheckFreq)
  ) {
    return {
      mode: 'fixed_debt',
      debt_amount: obj.debt_amount,
      check_frequency: obj.check_frequency as LeverageCheckFreq,
    };
  }
  if (
    obj.mode === 'max_leverage' &&
    typeof obj.max_leverage === 'number' &&
    Number.isFinite(obj.max_leverage) &&
    obj.max_leverage >= 1 &&
    obj.max_leverage <= 5
  ) {
    return {
      mode: 'max_leverage',
      max_leverage: obj.max_leverage,
    };
  }
  return null;
}

export function formatBorrowRate(rate: BorrowRate): string {
  if (rate.kind === 'fixed') {
    return `${rate.rate_pct}% fixed`;
  }
  return rate.spread_pct === 0 ? '^IRX' : `^IRX + ${rate.spread_pct}%`;
}

function parseTimeBasedSchedule(raw: Record<string, unknown>): RebalanceSchedule | null {
  const scheduleObj =
    raw.schedule && typeof raw.schedule === 'object'
      ? (raw.schedule as Record<string, unknown>)
      : raw;

  if (
    (scheduleObj.mode === 'calendar' || raw.schedule === undefined) &&
    typeof scheduleObj.cadence === 'string' &&
    VALID_REBALANCE_CADENCES.has(scheduleObj.cadence as RebalanceCadence)
  ) {
    return { mode: 'calendar', cadence: scheduleObj.cadence as RebalanceCadence };
  }

  if (
    (scheduleObj.mode === 'interval' || raw.schedule === undefined) &&
    typeof scheduleObj.start_date === 'string' &&
    ISO_DATE_PATTERN.test(scheduleObj.start_date.trim()) &&
    typeof scheduleObj.interval_days === 'number' &&
    Number.isInteger(scheduleObj.interval_days) &&
    scheduleObj.interval_days >= 1 &&
    scheduleObj.interval_days <= 3650
  ) {
    return {
      mode: 'interval',
      start_date: scheduleObj.start_date.trim(),
      interval_days: scheduleObj.interval_days,
    };
  }

  return null;
}

export function isValidStrategy(raw: unknown): raw is Strategy {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (typeof c.name !== 'string' || c.name.trim().length === 0) return false;

  if (c.kind === 'trend_following') {
    return (
      typeof c.fast_lookback_days === 'number' &&
      Number.isInteger(c.fast_lookback_days) &&
      c.fast_lookback_days > 0 &&
      typeof c.slow_lookback_days === 'number' &&
      Number.isInteger(c.slow_lookback_days) &&
      c.slow_lookback_days > c.fast_lookback_days &&
      typeof c.check_frequency === 'string' &&
      VALID_TREND_FREQS.has(c.check_frequency as TrendRebalanceFreq) &&
      (c.cash_ticker === undefined ||
        c.cash_ticker === null ||
        typeof c.cash_ticker === 'string')
    );
  }

  if (c.kind === 'dca') {
    return (
      typeof c.direction === 'string' &&
      VALID_DCA_DIRECTIONS.has(c.direction as CashFlowDirection) &&
      typeof c.amount === 'number' &&
      Number.isFinite(c.amount) &&
      c.amount > 0 &&
      typeof c.frequency === 'string' &&
      VALID_DCA_FREQS.has(c.frequency as DcaFrequency)
    );
  }

  if (c.kind === 'drift_band_rebalance') {
    return (
      typeof c.threshold_pct === 'number' &&
      Number.isFinite(c.threshold_pct) &&
      c.threshold_pct >= 0.1 &&
      c.threshold_pct < 100
    );
  }

  if (c.kind === 'time_based_rebalance') {
    return parseTimeBasedSchedule(c) !== null;
  }

  if (c.kind === 'risk_parity') {
    return (
      typeof c.vol_lookback_days === 'number' &&
      Number.isInteger(c.vol_lookback_days) &&
      c.vol_lookback_days >= 5 &&
      c.vol_lookback_days <= 504 &&
      typeof c.check_frequency === 'string' &&
      VALID_TREND_FREQS.has(c.check_frequency as TrendRebalanceFreq)
    );
  }

  if (c.kind === 'volatility_targeting') {
    return (
      typeof c.target_vol_pct === 'number' &&
      Number.isFinite(c.target_vol_pct) &&
      c.target_vol_pct > 0 &&
      c.target_vol_pct <= 100 &&
      typeof c.vol_lookback_days === 'number' &&
      Number.isInteger(c.vol_lookback_days) &&
      c.vol_lookback_days >= 5 &&
      c.vol_lookback_days <= 504 &&
      (c.target_mode === 'fixed' || c.target_mode === 'breadth_scaled') &&
      typeof c.check_frequency === 'string' &&
      VALID_TREND_FREQS.has(c.check_frequency as TrendRebalanceFreq)
    );
  }

  if (c.kind === 'leverage') {
    return parseLeverageMode(c.mode) !== null && parseBorrowRate(c.borrow_rate) !== null;
  }

  if (c.kind === 'dividend_reinvestment') {
    const policy = c.policy ?? c.mode;
    return policy === 'water_fill' || policy === 'drip';
  }

  if (c.kind === 'tax_drag') {
    const lotMethod = c.lot_method ?? 'fifo';
    return (
      (lotMethod === 'fifo' || lotMethod === 'hifo') &&
      typeof c.short_term_rate_pct === 'number' &&
      Number.isFinite(c.short_term_rate_pct) &&
      c.short_term_rate_pct >= 0 &&
      c.short_term_rate_pct <= 100 &&
      typeof c.long_term_rate_pct === 'number' &&
      Number.isFinite(c.long_term_rate_pct) &&
      c.long_term_rate_pct >= 0 &&
      c.long_term_rate_pct <= 100 &&
      typeof c.dividend_rate_pct === 'number' &&
      Number.isFinite(c.dividend_rate_pct) &&
      c.dividend_rate_pct >= 0 &&
      c.dividend_rate_pct <= 100
    );
  }

  return false;
}

function isLegacyWrappedStrategy(raw: unknown): raw is { id: string; spec: Strategy } {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return typeof c.id === 'string' && c.id.startsWith('strat-') && isValidStrategy(c.spec);
}

/**
 * Deterministic, content-based canonical identity key for an immutable `Strategy` value.
 * Two strategies with the same kind and parameters always produce the exact same key.
 */
export function strategyKey(strategy: Strategy): string {
  const norm = normalizeStrategy(strategy);
  switch (norm.kind) {
    case 'drift_band_rebalance':
      return `drift_band_rebalance:${norm.threshold_pct}`;
    case 'time_based_rebalance':
      return norm.schedule.mode === 'calendar'
        ? `time_based_rebalance:cadence:${norm.schedule.cadence}`
        : `time_based_rebalance:interval:${norm.schedule.start_date}:${norm.schedule.interval_days}`;
    case 'risk_parity':
      return `risk_parity:${norm.vol_lookback_days}:${norm.check_frequency}`;
    case 'trend_following':
      return `trend_following:${norm.fast_lookback_days}:${norm.slow_lookback_days}:${norm.check_frequency}:${norm.cash_ticker ?? ''}`;
    case 'volatility_targeting':
      return `volatility_targeting:${norm.target_vol_pct}:${norm.vol_lookback_days}:${norm.target_mode}:${norm.check_frequency}`;
    case 'leverage': {
      const rateKey =
        norm.borrow_rate.kind === 'fixed'
          ? `fixed:${norm.borrow_rate.rate_pct}`
          : `rf:${norm.borrow_rate.spread_pct}`;
      if (norm.mode.mode === 'fixed_ratio') {
        return `leverage:fixed_ratio:${norm.mode.target_leverage}:${norm.mode.check_frequency}:${rateKey}`;
      }
      if (norm.mode.mode === 'fixed_debt') {
        return `leverage:fixed_debt:${norm.mode.debt_amount}:${norm.mode.check_frequency}:${rateKey}`;
      }
      return `leverage:max_leverage:${norm.mode.max_leverage}:${rateKey}`;
    }
    case 'dca':
      return `dca:${norm.direction}:${norm.amount}:${norm.frequency}`;
    case 'dividend_reinvestment':
      return `dividend_reinvestment:${norm.policy}`;
    case 'tax_drag':
      return `tax_drag:${norm.lot_method}:${norm.short_term_rate_pct}:${norm.long_term_rate_pct}:${norm.dividend_rate_pct}`;
  }
}

export interface DedupeStrategiesResult {
  strategies: Strategy[];
  /** True when duplicates were removed or legacy names/wrappers were normalized. */
  changed: boolean;
}

export interface LoadStrategiesResult extends DedupeStrategiesResult {
  /** Maps any legacy `{ id, spec }` wrapper ID -> its normalized immutable Strategy value for one-time portfolio migration. */
  legacyById: Map<string, Strategy>;
}

/**
 * Normalizes every strategy to its deterministic name and collapses duplicates by content key.
 */
export function dedupeStrategies(rawStrategies: readonly Strategy[]): DedupeStrategiesResult {
  const strategies: Strategy[] = [];
  const seen = new Set<string>();
  let changed = false;

  for (const item of rawStrategies) {
    const clean = normalizeStrategy(item);
    if (clean.name !== item.name) {
      changed = true;
    }
    const key = strategyKey(clean);
    if (seen.has(key)) {
      changed = true;
      continue;
    }
    seen.add(key);
    strategies.push(clean);
  }

  return { strategies, changed };
}

export function loadStrategiesWithMigration(storage?: Storage): LoadStrategiesResult {
  const store = getStorage(storage);
  if (!store) return { strategies: [], legacyById: new Map(), changed: false };
  try {
    const raw = store.getItem(STRATEGIES_STORAGE_KEY);
    if (!raw) return { strategies: [], legacyById: new Map(), changed: false };
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return { strategies: [], legacyById: new Map(), changed: false };

    const unwrapped: Strategy[] = [];
    const legacyById = new Map<string, Strategy>();
    let migratedWrapper = false;

    for (const entry of parsed.slice(0, MAX_SAVED_STRATEGIES)) {
      if (isValidStrategy(entry)) {
        unwrapped.push(entry);
      } else if (isLegacyWrappedStrategy(entry)) {
        const clean = normalizeStrategy(entry.spec);
        legacyById.set(entry.id, clean);
        unwrapped.push(clean);
        migratedWrapper = true;
      }
    }

    const deduped = dedupeStrategies(unwrapped);
    return {
      strategies: deduped.strategies,
      legacyById,
      changed: migratedWrapper || deduped.changed,
    };
  } catch {
    return { strategies: [], legacyById: new Map(), changed: false };
  }
}

export function loadStrategies(storage?: Storage): Strategy[] {
  return loadStrategiesWithMigration(storage).strategies;
}

export function persistStrategies(items: readonly Strategy[], storage?: Storage): void {
  const store = getStorage(storage);
  if (!store) return;
  try {
    store.setItem(STRATEGIES_STORAGE_KEY, JSON.stringify(items.slice(0, MAX_SAVED_STRATEGIES)));
  } catch {
    // Ignore storage quota or private-browsing errors
  }
}

function capitalizeWord(value: string): string {
  return value.length > 0 ? `${value[0].toUpperCase()}${value.slice(1)}` : value;
}

/**
 * Generates a canonical, deterministic display name directly from a strategy's type and parameters.
 * Examples: `"Drift Band ±3%"`, `"Rebalance Quarterly"`, `"DCA +$100 Weekly"`, `"Trend 21/126d Weekly"`.
 */
export function formatStrategyName(strategy: Strategy): string {
  switch (strategy.kind) {
    case 'drift_band_rebalance':
      return `Drift Band ±${strategy.threshold_pct}%`;
    case 'time_based_rebalance':
      return strategy.schedule.mode === 'calendar'
        ? `Rebalance ${capitalizeWord(strategy.schedule.cadence)}`
        : `Rebalance Every ${strategy.schedule.interval_days}d`;
    case 'risk_parity':
      return `Risk Parity ${strategy.vol_lookback_days}d ${capitalizeWord(strategy.check_frequency)}`;
    case 'trend_following': {
      const cash = strategy.cash_ticker?.trim().toUpperCase();
      const dest = cash ? ` → ${cash}` : '';
      return `Trend ${strategy.fast_lookback_days}/${strategy.slow_lookback_days}d ${capitalizeWord(strategy.check_frequency)}${dest}`;
    }
    case 'volatility_targeting': {
      const modeSuffix = strategy.target_mode === 'breadth_scaled' ? ' Breadth' : '';
      return `Vol Target ${strategy.target_vol_pct}% ${strategy.vol_lookback_days}d ${capitalizeWord(strategy.check_frequency)}${modeSuffix}`;
    }
    case 'leverage': {
      const rate = formatBorrowRate(strategy.borrow_rate);
      if (strategy.mode.mode === 'fixed_ratio') {
        return `Fixed Leverage ${strategy.mode.target_leverage}x ${capitalizeWord(strategy.mode.check_frequency)} (${rate})`;
      }
      if (strategy.mode.mode === 'fixed_debt') {
        const amt = strategy.mode.debt_amount.toLocaleString('en-US', {
          maximumFractionDigits: 2,
        });
        return `Fixed Debt $${amt} ${capitalizeWord(strategy.mode.check_frequency)} (${rate})`;
      }
      return `Max Leverage ${strategy.mode.max_leverage}x (${rate})`;
    }
    case 'dca': {
      const sign = strategy.direction === 'contribute' ? '+' : '-';
      const formattedAmt = strategy.amount.toLocaleString('en-US', { maximumFractionDigits: 2 });
      return `DCA ${sign}$${formattedAmt} ${capitalizeWord(strategy.frequency)}`;
    }
    case 'dividend_reinvestment':
      return strategy.policy === 'water_fill'
        ? 'Dividend Reinvestment (Water-Fill)'
        : 'Dividend Reinvestment (DRIP)';
    case 'tax_drag': {
      const methodLabel = strategy.lot_method === 'hifo' ? 'HIFO' : 'FIFO';
      return `Tax Drag (${methodLabel} ${strategy.short_term_rate_pct}/${strategy.long_term_rate_pct}/${strategy.dividend_rate_pct}%)`;
    }
  }
}

export function normalizeStrategy(strategy: Strategy): Strategy {
  if (strategy.kind === 'trend_following') {
    const cash = strategy.cash_ticker?.trim().toUpperCase();
    const cleaned: Strategy = {
      ...strategy,
      cash_ticker: cash && cash.length > 0 ? cash : null,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'time_based_rebalance') {
    // Also normalizes legacy flat `{ cadence }` / `{ start_date, interval_days }` storage shapes.
    const schedule =
      parseTimeBasedSchedule(strategy as unknown as Record<string, unknown>) ?? strategy.schedule;
    const cleaned: Strategy = {
      kind: 'time_based_rebalance',
      name: '',
      schedule:
        schedule.mode === 'calendar'
          ? { mode: 'calendar', cadence: schedule.cadence }
          : {
              mode: 'interval',
              start_date: schedule.start_date.trim(),
              interval_days: schedule.interval_days,
            },
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'volatility_targeting') {
    const target_mode: VolTargetMode =
      strategy.target_mode === 'fixed' ? 'fixed' : 'breadth_scaled';
    const cleaned: Strategy = {
      kind: 'volatility_targeting',
      name: '',
      target_vol_pct: strategy.target_vol_pct,
      vol_lookback_days: strategy.vol_lookback_days,
      target_mode,
      check_frequency: strategy.check_frequency,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'leverage') {
    const mode = parseLeverageMode(strategy.mode) ?? strategy.mode;
    const borrow_rate = parseBorrowRate(strategy.borrow_rate) ?? {
      kind: 'risk_free_plus_spread',
      spread_pct: DEFAULT_BORROW_SPREAD_PCT,
    };
    const cleaned: Strategy = {
      kind: 'leverage',
      name: '',
      mode,
      borrow_rate,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'dividend_reinvestment') {
    const raw = strategy as unknown as { policy?: unknown; mode?: unknown };
    const policy = raw.policy === 'drip' || raw.mode === 'drip' ? 'drip' : 'water_fill';
    const cleaned: Strategy = {
      kind: 'dividend_reinvestment',
      name: '',
      policy,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'tax_drag') {
    const cleaned: Strategy = {
      kind: 'tax_drag',
      name: '',
      lot_method: strategy.lot_method === 'hifo' ? 'hifo' : 'fifo',
      short_term_rate_pct: strategy.short_term_rate_pct,
      long_term_rate_pct: strategy.long_term_rate_pct,
      dividend_rate_pct: strategy.dividend_rate_pct,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  return {
    ...strategy,
    name: formatStrategyName(strategy).slice(0, 48),
  };
}

export function upsertStrategy(
  existing: readonly Strategy[],
  strategy: Strategy
): { items: Strategy[]; saved: Strategy } {
  const clean = normalizeStrategy(strategy);
  const targetKey = strategyKey(clean);

  const existingIdx = existing.findIndex((item) => strategyKey(item) === targetKey);
  if (existingIdx >= 0) {
    const items = existing.map((item, idx) => (idx === existingIdx ? clean : item));
    return { items, saved: clean };
  }

  const items = [...existing, clean].slice(-MAX_SAVED_STRATEGIES);
  return { items, saved: clean };
}

export function removeStrategy(existing: readonly Strategy[], targetKey: string): Strategy[] {
  return existing.filter((item) => strategyKey(item) !== targetKey);
}

export function dedupeStrategyValues(strategies: readonly Strategy[]): Strategy[] {
  const out: Strategy[] = [];
  const seen = new Set<string>();
  for (const s of strategies) {
    const clean = normalizeStrategy(s);
    const key = strategyKey(clean);
    if (!seen.has(key)) {
      seen.add(key);
      out.push(clean);
    }
  }
  return out;
}

/**
 * Normalizes a `Portfolio` tree: trims names, uppercases ticker symbols, deduplicates strategies,
 * and omits empty `strategies` arrays so values are canonical everywhere.
 */
export function normalizePortfolio(portfolio: Portfolio): Portfolio {
  const slices: PortfolioSlice[] = portfolio.slices.map((slice) =>
    slice.kind === 'ticker'
      ? { kind: 'ticker', symbol: slice.symbol.trim().toUpperCase(), weight: slice.weight }
      : { kind: 'portfolio', portfolio: normalizePortfolio(slice.portfolio), weight: slice.weight }
  );
  const strategies = dedupeStrategyValues(portfolio.strategies ?? []);
  return {
    name: portfolio.name.trim() || 'Custom Portfolio',
    slices,
    ...(strategies.length > 0 ? { strategies } : {}),
  };
}

/**
 * Deterministic, order-independent recursive signature of a `Portfolio`'s structure and built-in
 * strategies (ignoring cosmetic names so renames keep the same structural identity).
 */
export function portfolioSignature(
  portfolio: Pick<Portfolio, 'slices' | 'strategies'>
): string {
  const sliceSig = portfolio.slices
    .map((s) =>
      s.kind === 'portfolio'
        ? `p:(${portfolioSignature(s.portfolio)}):${Number(s.weight.toFixed(4))}`
        : `t:${s.symbol.trim().toUpperCase()}:${Number(s.weight.toFixed(4))}`
    )
    .sort()
    .join('|');
  const stratList = portfolio.strategies ?? [];
  const stratSig =
    stratList.length > 0 ? `::ns:${stratList.map(strategyKey).sort().join(',')}` : '';
  return `${sliceSig}${stratSig}`;
}

/** Canonical content-based identity key for an immutable `Portfolio` value. */
export function portfolioKey(portfolio: Pick<Portfolio, 'slices' | 'strategies'>): string {
  return portfolioSignature(portfolio);
}

/** Returns true if `portfolio` or any nested sub-portfolio matches `targetKey`. */
export function portfolioContainsKey(portfolio: Portfolio, targetKey: string): boolean {
  if (portfolioKey(portfolio) === targetKey) return true;
  return portfolio.slices.some(
    (s) => s.kind === 'portfolio' && portfolioContainsKey(s.portfolio, targetKey)
  );
}

/** Returns true if `portfolio` (or any nested sub-portfolio / inline slice) uses `targetStrategyKey`. */
export function portfolioUsesStrategy(portfolio: Portfolio, targetStrategyKey: string): boolean {
  if (portfolio.strategies?.some((s) => strategyKey(s) === targetStrategyKey)) {
    return true;
  }
  return portfolio.slices.some(
    (s) => s.kind === 'portfolio' && portfolioUsesStrategy(s.portfolio, targetStrategyKey)
  );
}

/** Returns all portfolios in `portfolios` that reference `targetStrategyKey` directly or recursively. */
export function portfoliosUsingStrategy(
  portfolios: readonly Portfolio[],
  targetStrategyKey: string
): Portfolio[] {
  return portfolios.filter((p) => portfolioUsesStrategy(p, targetStrategyKey));
}

/** Returns all other portfolios in `portfolios` that nest `targetPortfolioKey` inside their slices. */
export function portfoliosUsingPortfolio(
  portfolios: readonly Portfolio[],
  targetPortfolioKey: string
): Portfolio[] {
  return portfolios.filter(
    (p) =>
      portfolioKey(p) !== targetPortfolioKey &&
      p.slices.some(
        (s) => s.kind === 'portfolio' && portfolioContainsKey(s.portfolio, targetPortfolioKey)
      )
  );
}

/** Immutably replaces any portfolio node matching `targetKey` inside `portfolio` with `replacement`. */
export function replacePortfolioInTree(
  portfolio: Portfolio,
  targetKey: string,
  replacement: Portfolio
): Portfolio {
  if (portfolioKey(portfolio) === targetKey) {
    return normalizePortfolio(replacement);
  }
  let changed = false;
  const nextSlices: PortfolioSlice[] = portfolio.slices.map((slice) => {
    if (slice.kind !== 'portfolio') return slice;
    const nextChild = replacePortfolioInTree(slice.portfolio, targetKey, replacement);
    if (nextChild !== slice.portfolio) {
      changed = true;
      return { ...slice, portfolio: nextChild };
    }
    return slice;
  });
  return changed ? { ...portfolio, slices: nextSlices } : portfolio;
}

/**
 * Compiles a `Backtest` into a single `Portfolio` tree for the Rust engine.
 *
 * - Nested sub-portfolios keep their own built-in `strategies` isolated inside their nodes.
 * - On the root node, the portfolio's native `strategies` are placed BEFORE the backtest's
 *   `overlay_strategies` so Rust's `StrategyPhase` stable-sort runs cross-phase rules in financial
 *   order (`CashFlow -> BaseAllocation -> SignalOverlay -> RiskScaling -> RebalanceCheck`) while
 *   preserving native-before-overlay ordering within the same phase.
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
 * Derives effective leaf ticker allocations directly from a portfolio's canonical `slices` tree.
 */
export function computePortfolioLeafAllocations(
  portfolio: Pick<Portfolio, 'slices'>
): AllocationInput[] {
  return computeEffectiveLeafAllocations(portfolio.slices);
}

export function computeEffectiveLeafAllocations(
  slices: readonly PortfolioSlice[]
): AllocationInput[] {
  const totals = new Map<string, number>();

  function walk(nodeSlices: readonly PortfolioSlice[], scale: number, depth: number): void {
    if (depth > MAX_RESOLVE_DEPTH) return;
    for (const slice of nodeSlices) {
      if (!Number.isFinite(slice.weight) || slice.weight <= 0) continue;
      const scaled = scale * slice.weight;
      if (slice.kind === 'ticker') {
        const sym = slice.symbol.trim().toUpperCase();
        if (!sym) continue;
        totals.set(sym, (totals.get(sym) ?? 0) + scaled);
      } else {
        walk(slice.portfolio.slices, scaled / 100, depth + 1);
      }
    }
  }

  walk(slices, 1, 0);
  return Array.from(totals.entries())
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([ticker, weight]) => ({ ticker, weight: Number(weight.toFixed(4)) }));
}

export function formatStrategySummary(strategy: Strategy): string {
  if (strategy.kind === 'trend_following') {
    const dest = strategy.cash_ticker ? `→ ${strategy.cash_ticker}` : '→ Cash';
    return `Trend ${strategy.fast_lookback_days}d/${strategy.slow_lookback_days}d · ${strategy.check_frequency} ${dest}`;
  }
  if (strategy.kind === 'drift_band_rebalance') {
    return `Rebalance · Drift ±${strategy.threshold_pct}%`;
  }
  if (strategy.kind === 'time_based_rebalance') {
    if (strategy.schedule.mode === 'calendar') {
      const label =
        strategy.schedule.cadence.charAt(0).toUpperCase() + strategy.schedule.cadence.slice(1);
      return `Rebalance · ${label}`;
    }
    return `Rebalance · every ${strategy.schedule.interval_days}d from ${strategy.schedule.start_date}`;
  }
  if (strategy.kind === 'risk_parity') {
    return `Risk Parity · ${strategy.vol_lookback_days}d vol · ${strategy.check_frequency}`;
  }
  if (strategy.kind === 'volatility_targeting') {
    const modeLabel = strategy.target_mode === 'breadth_scaled' ? ' · breadth-scaled' : ' · fixed';
    return `Vol Target ${strategy.target_vol_pct}% · ${strategy.vol_lookback_days}d · ${strategy.check_frequency}${modeLabel}`;
  }
  if (strategy.kind === 'leverage') {
    const rate = formatBorrowRate(strategy.borrow_rate);
    if (strategy.mode.mode === 'fixed_ratio') {
      return `Fixed Leverage · ${strategy.mode.target_leverage}x · ${strategy.mode.check_frequency} · ${rate}`;
    }
    if (strategy.mode.mode === 'fixed_debt') {
      const amt = strategy.mode.debt_amount.toLocaleString('en-US', { maximumFractionDigits: 0 });
      return `Fixed Debt · $${amt} · ${strategy.mode.check_frequency} · ${rate}`;
    }
    return `Max Leverage · up to ${strategy.mode.max_leverage}x · ${rate}`;
  }
  if (strategy.kind === 'dividend_reinvestment') {
    return strategy.policy === 'water_fill'
      ? 'Dividends · Water-fill underweight slices (Default)'
      : 'Dividends · Reinvest in same equity (DRIP)';
  }
  if (strategy.kind === 'tax_drag') {
    const methodLabel = strategy.lot_method === 'hifo' ? 'HIFO' : 'FIFO';
    return `Annual Tax Drag · ${methodLabel} · ${strategy.short_term_rate_pct}% ST / ${strategy.long_term_rate_pct}% LT / ${strategy.dividend_rate_pct}% Div (paid Apr 15)`;
  }
  const sign = strategy.direction === 'contribute' ? '+' : '-';
  const formattedAmt = `$${strategy.amount.toLocaleString('en-US', { maximumFractionDigits: 0 })}`;
  return `DCA ${sign}${formattedAmt} · ${strategy.frequency}`;
}

/** Matches Rust `StrategyPhase` execution order so portfolio display names are order-independent. */
export function strategyPhaseRank(strategy: Strategy): number {
  switch (strategy.kind) {
    case 'dca':
    case 'dividend_reinvestment':
    case 'tax_drag':
      return 0;
    case 'risk_parity':
      return 1;
    case 'trend_following':
      return 2;
    case 'volatility_targeting':
    case 'leverage':
      return 3;
    case 'drift_band_rebalance':
    case 'time_based_rebalance':
      return 4;
  }
}

const DCA_FREQ_UNIT: Record<DcaFrequency, string> = {
  weekly: '/week',
  biweekly: '/2wk',
  monthly: '/mo',
  quarterly: '/qtr',
};

/** Abbreviated human-readable tag appended after a portfolio's base name. */
export function formatShortStrategyTag(strategy: Strategy): string {
  if (strategy.kind === 'dca') {
    const sign = strategy.direction === 'withdraw' ? '-' : '';
    const amount = `$${strategy.amount.toLocaleString('en-US', { maximumFractionDigits: 0 })}`;
    return `${sign}${amount}${DCA_FREQ_UNIT[strategy.frequency]}`;
  }
  if (strategy.kind === 'drift_band_rebalance') {
    return `±${strategy.threshold_pct}% rebalance`;
  }
  if (strategy.kind === 'time_based_rebalance') {
    return strategy.schedule.mode === 'calendar'
      ? `${strategy.schedule.cadence} rebalance`
      : `${strategy.schedule.interval_days}d rebalance`;
  }
  if (strategy.kind === 'risk_parity') {
    return `RP ${strategy.vol_lookback_days}d`;
  }
  if (strategy.kind === 'trend_following') {
    const dest = strategy.cash_ticker ? `→${strategy.cash_ticker}` : '';
    return `Trend ${strategy.fast_lookback_days}/${strategy.slow_lookback_days}${dest}`;
  }
  if (strategy.kind === 'dividend_reinvestment') {
    return strategy.policy === 'water_fill' ? 'Div Water-Fill' : 'DRIP';
  }
  if (strategy.kind === 'tax_drag') {
    return `Tax ${strategy.short_term_rate_pct}/${strategy.long_term_rate_pct}/${strategy.dividend_rate_pct}%`;
  }
  if (strategy.kind === 'leverage') {
    if (strategy.mode.mode === 'fixed_ratio') {
      return `${strategy.mode.target_leverage}x lev`;
    }
    if (strategy.mode.mode === 'fixed_debt') {
      const amt = strategy.mode.debt_amount.toLocaleString('en-US', { maximumFractionDigits: 0 });
      return `$${amt} debt`;
    }
    return `max ${strategy.mode.max_leverage}x lev`;
  }
  return `${strategy.target_vol_pct}% vol`;
}

/** Formats `PORTFOLIO_NAME` + abbreviated strategy tags in canonical phase order. */
export function formatPortfolioDisplayName(
  baseName: string,
  strategies: readonly Strategy[]
): string {
  const cleanBase = baseName.trim() || 'Custom Portfolio';
  if (strategies.length === 0) return cleanBase;
  const ordered = [...strategies].sort((a, b) => strategyPhaseRank(a) - strategyPhaseRank(b));
  const suffix = ordered.map(formatShortStrategyTag).join(' ');
  if (cleanBase.toLowerCase().endsWith(suffix.toLowerCase())) {
    return cleanBase;
  }
  return `${cleanBase} ${suffix}`;
}

/**
 * Formats a Backtest's display name as `PORTFOLIO_NAME` + short tags for **overlay strategies only**.
 * Native portfolio strategies (e.g. Prometheus Full Trend's built-in rules) are omitted from the suffix
 * because they are already part of the portfolio's identity.
 */
export function formatBacktestDisplayName(
  portfolioName: string,
  overlayStrategies: readonly Strategy[]
): string {
  return formatPortfolioDisplayName(portfolioName, overlayStrategies);
}

/**
 * Returns true when a nested portfolio is an inline single-ticker strategy wrapper
 * (100% of one ticker named after that ticker, with slice-level strategies) rather than
 * a standalone reusable saved sub-portfolio.
 */
export function isInlineTickerPortfolio(portfolio: Portfolio): boolean {
  if (portfolio.slices.length !== 1) return false;
  const only = portfolio.slices[0];
  if (only.kind !== 'ticker') return false;
  return (
    Math.abs(only.weight - 100) <= 0.01 &&
    portfolio.name.trim().toUpperCase() === only.symbol.trim().toUpperCase() &&
    (portfolio.strategies?.length ?? 0) > 0
  );
}

/**
 * Collects human-readable slice-level strategy entries from inline single-ticker sleeves
 * (e.g. `{ symbol: 'VT', strategy }`) for display in portfolio summaries.
 */
export function collectInlineSliceStrategies(
  portfolio: Pick<Portfolio, 'slices'>
): Array<{ symbol: string; strategy: Strategy }> {
  const out: Array<{ symbol: string; strategy: Strategy }> = [];
  for (const slice of portfolio.slices) {
    if (slice.kind === 'portfolio' && isInlineTickerPortfolio(slice.portfolio)) {
      const symbol = slice.portfolio.slices[0].kind === 'ticker' ? slice.portfolio.slices[0].symbol : slice.portfolio.name;
      for (const strategy of slice.portfolio.strategies ?? []) {
        out.push({ symbol, strategy });
      }
    }
  }
  return out;
}

export interface NestedBuiltInStrategy {
  /** Hierarchical sleeve path (e.g. `"KISS"`, `"VT"`, or `"KISS › IBIT"`). */
  readonly scope: string;
  readonly strategy: Strategy;
}

/**
 * Recursively collects all built-in strategies attached to nested sub-portfolios and inline
 * single-ticker sleeves inside `portfolio` (excluding `portfolio`'s own root `strategies`).
 */
export function collectNestedBuiltInStrategies(
  portfolio: Pick<Portfolio, 'slices'>
): NestedBuiltInStrategy[] {
  const out: NestedBuiltInStrategy[] = [];

  function walk(slices: readonly PortfolioSlice[], prefix: string, depth: number): void {
    if (depth > MAX_RESOLVE_DEPTH) return;
    for (const slice of slices) {
      if (slice.kind !== 'portfolio') continue;
      const child = slice.portfolio;
      const label =
        isInlineTickerPortfolio(child) && child.slices[0].kind === 'ticker'
          ? child.slices[0].symbol
          : child.name;
      const scope = prefix ? `${prefix} › ${label}` : label;
      for (const strategy of child.strategies ?? []) {
        out.push({ scope, strategy });
      }
      walk(child.slices, scope, depth + 1);
    }
  }

  walk(portfolio.slices, '', 0);
  return out;
}

export function formatBacktestLabel(
  backtest: Pick<Backtest, 'portfolio' | 'overlay_strategies'>
): string {
  return formatBacktestDisplayName(backtest.portfolio.name, backtest.overlay_strategies);
}

export function importSharedPortfolioSpec(
  spec: Portfolio,
  meta: {
    overlay_strategies?: readonly Strategy[];
  },
  initialPortfolios: readonly Portfolio[],
  initialStrategies: readonly Strategy[]
): {
  portfolios: Portfolio[];
  strategies: Strategy[];
  portfolio: Portfolio;
  overlayStrategies: Strategy[];
} {
  let portfolios = [...initialPortfolios];
  let strategies = [...initialStrategies];
  const hasExplicitOverlayField = meta.overlay_strategies !== undefined;

  function importNode(node: Portfolio, isRoot: boolean): {
    portfolio: Portfolio;
    rootLegacyOverlays: Strategy[];
  } {
    const nodeStrategies: Strategy[] = [];
    for (const strat of node.strategies ?? []) {
      const res = upsertStrategy(strategies, strat);
      strategies = res.items;
      nodeStrategies.push(res.saved);
    }

    const slices: PortfolioSlice[] = [];
    for (const slice of node.slices) {
      if (slice.kind === 'ticker') {
        slices.push({
          kind: 'ticker',
          symbol: slice.symbol.trim().toUpperCase(),
          weight: slice.weight,
        });
      } else {
        const child = importNode(slice.portfolio, false);
        slices.push({
          kind: 'portfolio',
          portfolio: child.portfolio,
          weight: slice.weight,
        });
      }
    }

    // Sub-portfolio strategies are ALWAYS native. On the root node:
    // - If the shared URL includes explicit `overlay_strategies`, `node.strategies` are native strategies.
    // - If legacy URL (no `overlay_strategies` field), treat root `node.strategies` as overlays so
    //   legacy links like "Kai Wealth + $100/wk DCA" keep their exact base portfolio + overlay split.
    const nativeStrategies = !isRoot || hasExplicitOverlayField ? nodeStrategies : [];
    const rootLegacyOverlays = isRoot && !hasExplicitOverlayField ? nodeStrategies : [];

    const candidate: Portfolio = normalizePortfolio({
      name: node.name,
      slices,
      ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
    });

    // Inline 1-ticker strategy sleeves stay embedded inside their parent without
    // cluttering the user's top-level Saved Portfolios list.
    if (!isRoot && isInlineTickerPortfolio(candidate)) {
      return { portfolio: candidate, rootLegacyOverlays };
    }

    const targetKey = portfolioKey(candidate);
    const identicalExisting = portfolios.find((p) => portfolioKey(p) === targetKey);

    let importedPortfolio: Portfolio;
    if (identicalExisting) {
      importedPortfolio = identicalExisting;
    } else {
      const saveAttempt = savePortfolioByAllocationKey(portfolios, candidate);
      if (saveAttempt.ok) {
        portfolios = saveAttempt.items;
        importedPortfolio = saveAttempt.saved;
      } else {
        let suffix = 2;
        let candidateName = `${candidate.name} ${suffix}`;
        while (
          portfolios.some((p) => p.name.trim().toLowerCase() === candidateName.toLowerCase())
        ) {
          suffix += 1;
          candidateName = `${candidate.name} ${suffix}`;
        }
        const upserted = upsertPortfolio(portfolios, {
          ...candidate,
          name: candidateName,
        });
        portfolios = upserted.items;
        importedPortfolio = upserted.saved;
      }
    }

    return { portfolio: importedPortfolio, rootLegacyOverlays };
  }

  const rootRes = importNode(spec, true);
  const overlayStrategies: Strategy[] = [...rootRes.rootLegacyOverlays];
  if (meta.overlay_strategies) {
    for (const overlay of meta.overlay_strategies) {
      const res = upsertStrategy(strategies, overlay);
      strategies = res.items;
      overlayStrategies.push(res.saved);
    }
  }

  return {
    portfolios,
    strategies,
    portfolio: rootRes.portfolio,
    overlayStrategies,
  };
}

function stripPortfolioSpecNames(spec: Portfolio): unknown {
  return {
    slices: spec.slices.map((slice) =>
      slice.kind === 'ticker'
        ? { k: 't', s: slice.symbol.trim().toUpperCase(), w: Math.round(slice.weight * 1e6) / 1e6 }
        : {
            k: 'p',
            w: Math.round(slice.weight * 1e6) / 1e6,
            p: stripPortfolioSpecNames(slice.portfolio),
          }
    ),
    strategies: (spec.strategies ?? []).map((strat) => {
      // Omit cosmetic strategy name so renaming a strategy/portfolio never triggers a redundant API fetch
      const { name: _ignored, ...rest } = strat;
      return rest;
    }),
  };
}

/**
 * Computes a deterministic cache key for a compiled backtest simulation.
 * Any change to allocations, nested sub-portfolios, native/overlay strategies, initial capital,
 * or risk-free rate produces a new key (automatically invalidating cached results), whereas pure
 * cosmetic renames keep the exact same key.
 */
export function computeBacktestSpecKey(
  compiledSpec: Portfolio,
  params: {
    initial_capital: number;
    risk_free_rate: RiskFreeRate;
  }
): string {
  return JSON.stringify({
    spec: stripPortfolioSpecNames(compiledSpec),
    c: params.initial_capital,
    rf: params.risk_free_rate,
  });
}

