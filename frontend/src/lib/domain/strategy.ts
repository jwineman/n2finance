import type {
  BorrowRate,
  CashFlowDirection,
  DcaFrequency,
  LeverageCheckFreq,
  LeverageMode,
  RebalanceCadence,
  RebalanceSchedule,
  Strategy,
  TrendRebalanceFreq,
  VolTargetMode,
} from '../../types';
import { ISO_DATE_PATTERN } from '../../utils';
import { formatTickerDisplay, normalizeTickerSymbol } from '../tickerSymbol';

export const STRATEGIES_STORAGE_KEY = 'portfolio-backtester:saved-strategies:v1';
export const MAX_SAVED_STRATEGIES = 20;
export const MIN_VOL_LOOKBACK_DAYS = 5;
export const MAX_VOL_LOOKBACK_DAYS = 504;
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
      c.vol_lookback_days >= MIN_VOL_LOOKBACK_DAYS &&
      c.vol_lookback_days <= MAX_VOL_LOOKBACK_DAYS &&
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
      c.vol_lookback_days >= MIN_VOL_LOOKBACK_DAYS &&
      c.vol_lookback_days <= MAX_VOL_LOOKBACK_DAYS &&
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
      const cash = strategy.cash_ticker ? normalizeTickerSymbol(strategy.cash_ticker) : '';
      const dest = cash ? ` → ${formatTickerDisplay(cash)}` : '';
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
    const cash = strategy.cash_ticker ? normalizeTickerSymbol(strategy.cash_ticker) : '';
    const cleaned: Strategy = {
      ...strategy,
      cash_ticker: cash.length > 0 ? cash : null,
    };
    return {
      ...cleaned,
      name: formatStrategyName(cleaned).slice(0, 48),
    };
  }
  if (strategy.kind === 'time_based_rebalance') {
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

export function formatStrategySummary(strategy: Strategy): string {
  switch (strategy.kind) {
    case 'trend_following': {
      const dest = strategy.cash_ticker ? `→ ${strategy.cash_ticker}` : '→ Cash';
      return `Trend ${strategy.fast_lookback_days}d/${strategy.slow_lookback_days}d · ${strategy.check_frequency} ${dest}`;
    }
    case 'drift_band_rebalance':
      return `Rebalance · Drift ±${strategy.threshold_pct}%`;
    case 'time_based_rebalance': {
      if (strategy.schedule.mode === 'calendar') {
        const label =
          strategy.schedule.cadence.charAt(0).toUpperCase() + strategy.schedule.cadence.slice(1);
        return `Rebalance · ${label}`;
      }
      return `Rebalance · every ${strategy.schedule.interval_days}d from ${strategy.schedule.start_date}`;
    }
    case 'risk_parity':
      return `Risk Parity · ${strategy.vol_lookback_days}d vol · ${strategy.check_frequency}`;
    case 'volatility_targeting': {
      const modeLabel =
        strategy.target_mode === 'breadth_scaled' ? ' · breadth-scaled' : ' · fixed';
      return `Vol Target ${strategy.target_vol_pct}% · ${strategy.vol_lookback_days}d · ${strategy.check_frequency}${modeLabel}`;
    }
    case 'leverage': {
      const rate = formatBorrowRate(strategy.borrow_rate);
      if (strategy.mode.mode === 'fixed_ratio') {
        return `Fixed Leverage · ${strategy.mode.target_leverage}x · ${strategy.mode.check_frequency} · ${rate}`;
      }
      if (strategy.mode.mode === 'fixed_debt') {
        const amt = strategy.mode.debt_amount.toLocaleString('en-US', {
          maximumFractionDigits: 0,
        });
        return `Fixed Debt · $${amt} · ${strategy.mode.check_frequency} · ${rate}`;
      }
      return `Max Leverage · up to ${strategy.mode.max_leverage}x · ${rate}`;
    }
    case 'dividend_reinvestment':
      return strategy.policy === 'water_fill'
        ? 'Dividends · Water-fill underweight slices (Default)'
        : 'Dividends · Reinvest in same equity (DRIP)';
    case 'tax_drag': {
      const methodLabel = strategy.lot_method === 'hifo' ? 'HIFO' : 'FIFO';
      return `Annual Tax Drag · ${methodLabel} · ${strategy.short_term_rate_pct}% ST / ${strategy.long_term_rate_pct}% LT / ${strategy.dividend_rate_pct}% Div (paid Apr 15)`;
    }
    case 'dca': {
      const sign = strategy.direction === 'contribute' ? '+' : '-';
      const formattedAmt = `$${strategy.amount.toLocaleString('en-US', { maximumFractionDigits: 0 })}`;
      return `DCA ${sign}${formattedAmt} · ${strategy.frequency}`;
    }
  }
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
  switch (strategy.kind) {
    case 'dca': {
      const sign = strategy.direction === 'withdraw' ? '-' : '';
      const amount = `$${strategy.amount.toLocaleString('en-US', { maximumFractionDigits: 0 })}`;
      return `${sign}${amount}${DCA_FREQ_UNIT[strategy.frequency]}`;
    }
    case 'drift_band_rebalance':
      return `±${strategy.threshold_pct}% rebalance`;
    case 'time_based_rebalance':
      return strategy.schedule.mode === 'calendar'
        ? `${strategy.schedule.cadence} rebalance`
        : `${strategy.schedule.interval_days}d rebalance`;
    case 'risk_parity':
      return `RP ${strategy.vol_lookback_days}d`;
    case 'trend_following': {
      const dest = strategy.cash_ticker ? `→${strategy.cash_ticker}` : '';
      return `Trend ${strategy.fast_lookback_days}/${strategy.slow_lookback_days}${dest}`;
    }
    case 'dividend_reinvestment':
      return strategy.policy === 'water_fill' ? 'Div Water-Fill' : 'DRIP';
    case 'tax_drag':
      return `Tax ${strategy.short_term_rate_pct}/${strategy.long_term_rate_pct}/${strategy.dividend_rate_pct}%`;
    case 'leverage': {
      if (strategy.mode.mode === 'fixed_ratio') {
        return `${strategy.mode.target_leverage}x lev`;
      }
      if (strategy.mode.mode === 'fixed_debt') {
        const amt = strategy.mode.debt_amount.toLocaleString('en-US', {
          maximumFractionDigits: 0,
        });
        return `$${amt} debt`;
      }
      return `max ${strategy.mode.max_leverage}x lev`;
    }
    case 'volatility_targeting':
      return `${strategy.target_vol_pct}% vol`;
  }
}
