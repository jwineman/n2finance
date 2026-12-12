import { formatTickerDisplay } from '../lib/tickerSymbol';
import type { TickerCoverage } from '../types';

export interface ChartStartLimiter {
  readonly ticker: string;
  readonly startDate: string;
  readonly seriesLabel: string;
}

export interface VisibleSeriesStartBound {
  readonly startDate: string;
  readonly limitingTicker: string;
  readonly seriesLabel: string;
  readonly isFocused: boolean;
}

/**
 * Resolves the visible series that actually clamps the shared synced chart start date when
 * another enabled series starts strictly later than the currently selected portfolio.
 * Returns `null` when common-window syncing is off or the focused portfolio already sets
 * (or ties for) the latest start date.
 */
export function resolveChartStartLimiter(
  focusedStartDate: string,
  visibleSeries: readonly VisibleSeriesStartBound[],
  alignToCommonWindow: boolean
): ChartStartLimiter | null {
  if (!alignToCommonWindow || visibleSeries.length === 0) return null;

  let latest = visibleSeries[0];
  for (let i = 1; i < visibleSeries.length; i++) {
    const candidate = visibleSeries[i];
    if (candidate.startDate > latest.startDate) {
      latest = candidate;
    } else if (candidate.startDate === latest.startDate && candidate.isFocused) {
      latest = candidate;
    }
  }

  if (latest.isFocused || latest.startDate <= focusedStartDate) {
    return null;
  }

  return {
    ticker: latest.limitingTicker,
    startDate: latest.startDate,
    seriesLabel: latest.seriesLabel,
  };
}

interface BacktestWindowStripProps {
  startDate: string;
  avgRfPct: number;
  historicalRfUsed?: boolean;
  limitingTicker?: string;
  focusedPortfolioLabel?: string;
  chartStartLimiter?: ChartStartLimiter | null;
  tickerCoverage?: readonly TickerCoverage[];
}

export function BacktestWindowStrip({
  startDate,
  avgRfPct,
  historicalRfUsed = true,
  limitingTicker,
  focusedPortfolioLabel,
  chartStartLimiter = null,
  tickerCoverage = [],
}: BacktestWindowStripProps) {
  const limitingYear =
    (limitingTicker
      ? tickerCoverage.find((c) => c.ticker === limitingTicker)?.first_date.slice(0, 4)
      : undefined) ?? startDate.slice(0, 4);

  const limiterYear = chartStartLimiter?.startDate.slice(0, 4);

  return (
    <div className="mt-4 space-y-2.5 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3.5 py-3">
      <div className="flex flex-wrap items-center gap-2 text-xs">
        {chartStartLimiter && (
          <span
            title={`Synced chart MAX start (${chartStartLimiter.startDate}) is clamped by ${chartStartLimiter.ticker} in ${chartStartLimiter.seriesLabel} — toggle off newer series above to expand MAX back to ${limitingYear}.`}
            className="rounded-full border border-amber-500/40 bg-amber-500/15 px-2.5 py-0.5 text-[11px] text-amber-200"
          >
            Chart limited by:{' '}
            <strong className="font-mono">
              {chartStartLimiter.ticker} ({limiterYear})
            </strong>{' '}
            <span className="text-amber-200/80">in {chartStartLimiter.seriesLabel}</span>
          </span>
        )}
        {limitingTicker && (
          <span
            className={
              chartStartLimiter
                ? 'rounded-full border border-slate-700/80 bg-slate-900/80 px-2.5 py-0.5 text-[11px] text-slate-300'
                : 'rounded-full border border-amber-500/30 bg-amber-500/10 px-2.5 py-0.5 text-[11px] text-amber-200'
            }
          >
            Youngest ticker:{' '}
            <strong className="font-mono">
              {limitingTicker} ({limitingYear})
            </strong>
          </span>
        )}
        <span
          title={
            historicalRfUsed
              ? 'Sharpe ratio, cash yield, and margin financing use daily historical 3-month U.S. Treasury bill yields (^IRX)'
              : 'Sharpe ratio, cash yield, and margin financing use a fixed risk-free rate'
          }
          className="rounded-full border border-sky-500/30 bg-sky-500/10 px-2.5 py-0.5 font-mono text-[11px] text-sky-200"
        >
          Risk-Free Rate: {avgRfPct.toFixed(2)}%{' '}
          {historicalRfUsed ? 'avg (3M T-Bill)' : 'fixed'}
        </span>
      </div>

      {tickerCoverage.length > 0 && (
        <div className="space-y-1.5 border-t border-slate-800/70 pt-2">
          <p className="text-[11px] text-slate-400">
            Holdings in{' '}
            {focusedPortfolioLabel ? (
              <strong className="font-medium text-slate-200">{focusedPortfolioLabel}</strong>
            ) : (
              'the active portfolio'
            )}{' '}
            (selected above) —{' '}
            {chartStartLimiter ? (
              <>
                synced chart start ({chartStartLimiter.startDate}) is clamped by{' '}
                <strong className="font-mono font-medium text-amber-200">
                  {formatTickerDisplay(
                    chartStartLimiter.ticker,
                    tickerCoverage.find((c) => c.ticker === chartStartLimiter.ticker)?.name
                  )}
                </strong>{' '}
                in {chartStartLimiter.seriesLabel} (hide newer series above to expand MAX);{' '}
              </>
            ) : (
              'earliest price history sets the backtest start date; '
            )}
            <span className="font-mono text-amber-300">→</span> shows pre-launch proxy backfill.
          </p>
          <div className="flex flex-wrap items-center gap-1.5">
            {tickerCoverage.map((c) => (
              <span
                key={c.ticker}
                title={
                  c.proxy_ticker
                    ? `${c.ticker} priced via ${c.proxy_ticker} (${c.name ?? c.proxy_ticker}): ${c.first_date} to ${c.last_date} (${c.total_rows.toLocaleString()} daily bars)`
                    : `${c.name ? `${c.name} · ${c.ticker}` : c.ticker}: ${c.first_date} to ${c.last_date} (${c.total_rows.toLocaleString()} daily bars)`
                }
                className="inline-flex items-center gap-1 rounded-md border border-slate-800 bg-slate-950/80 px-2 py-0.5 font-mono text-[11px] text-slate-300"
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    c.origin === 'cache' ? 'bg-emerald-400' : 'bg-sky-400'
                  }`}
                />
                {formatTickerDisplay(c.ticker, c.name)}
                {c.proxy_ticker && <span className="text-amber-300">→{c.proxy_ticker}</span>}
                <span className="text-slate-500">({c.first_date.slice(0, 4)})</span>
              </span>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
