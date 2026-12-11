import { benchmarkSeriesColor } from './lib/seriesColors';
import type { SeriesEntry } from './types';

export { benchmarkSeriesColor };

/** Assigns a stable display color for each series entry (custom backtest or benchmark). */
export function resolveEntryColors(entries: readonly SeriesEntry[]): ReadonlyMap<string, string> {
  const colors = new Map<string, string>();
  let customBenchIdx = 0;
  for (const entry of entries) {
    colors.set(
      entry.ticker,
      entry.kind === 'backtest'
        ? entry.color
        : benchmarkSeriesColor(entry.ticker, customBenchIdx++)
    );
  }
  return colors;
}

/** Canonical `YYYY-MM-DD` ISO date validation pattern. */
export const ISO_DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;

/** Fallback fixed annualized 3-month Treasury yield (%) matching `core::backtest::DEFAULT_FALLBACK_RF_PCT`. */
export const DEFAULT_RISK_FREE_RATE_PCT = 4.36;

export const HOLDING_COLORS = [
  '#10b981', // emerald
  '#38bdf8', // sky
  '#f59e0b', // amber
  '#a78bfa', // violet
  '#fb7185', // rose
  '#2dd4bf', // teal
  '#fb923c', // orange
  '#818cf8', // indigo
  '#e879f9', // fuchsia
  '#a3e635', // lime
];

export function normalizeName(name: string): string {
  return name.trim().toLowerCase();
}

export function getStorage(storage?: Storage): Storage | null {
  if (storage) return storage;
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

export function formatPct(value: number, decimals = 2, showSign = false): string {
  const pct = value * 100;
  const sign = showSign && pct > 0 ? '+' : '';
  return `${sign}${pct.toFixed(decimals)}%`;
}

/** Formats an already-percentage weight (0–100) without IEEE-754 floating-point noise. */
export function formatWeightPct(weight: number, maxDecimals = 2): string {
  return `${Number(weight.toFixed(maxDecimals))}%`;
}

export function formatCurrency(value: number, decimals = 0): string {
  return new Intl.NumberFormat('en-US', {
    style: 'currency',
    currency: 'USD',
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  }).format(value);
}

export function formatSignedCurrency(value: number, decimals = 0): string {
  const zeroThreshold = 0.5 * 10 ** -decimals;
  if (Math.abs(value) < zeroThreshold) return formatCurrency(0, decimals);
  const sign = value > 0 ? '+' : '-';
  return `${sign}${formatCurrency(Math.abs(value), decimals)}`;
}

export function formatRatio(value: number): string {
  return value.toFixed(2);
}

/**
 * Downsamples a long time series by a uniform stride while always keeping the first, last, and
 * any caller-flagged points (e.g. rebalance events) so synchronized charts stay aligned.
 */
export function downsampleSeries<T>(
  series: readonly T[],
  mustKeep?: (item: T, index: number) => boolean
): T[] {
  const stride = series.length > 1400 ? Math.ceil(series.length / 1000) : 1;
  if (stride === 1) return [...series];
  const out: T[] = [];
  for (let i = 0; i < series.length; i += 1) {
    const item = series[i];
    const isEdge = i === 0 || i === series.length - 1;
    if (isEdge || i % stride === 0 || (mustKeep && mustKeep(item, i))) {
      out.push(item);
    }
  }
  return out;
}
