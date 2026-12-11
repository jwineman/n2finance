export { benchmarkSeriesColor, SERIES_COLORS } from './lib/seriesColors';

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

export function formatRatio(value: number): string {
  return value.toFixed(2);
}

export function formatTimestamp(unixSeconds: number): string {
  const d = new Date(unixSeconds * 1000);
  return d.toLocaleString('en-US', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}
