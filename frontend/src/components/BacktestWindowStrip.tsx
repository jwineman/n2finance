import type { TickerCoverage } from '../types';

interface BacktestWindowStripProps {
  startDate: string;
  avgRfPct: number;
  historicalRfUsed?: boolean;
  limitingTicker?: string;
  focusedPortfolioLabel?: string;
  tickerCoverage?: readonly TickerCoverage[];
  showPortfolioCoverage: boolean;
}

export function BacktestWindowStrip({
  startDate,
  avgRfPct,
  historicalRfUsed = true,
  limitingTicker,
  focusedPortfolioLabel,
  tickerCoverage = [],
  showPortfolioCoverage,
}: BacktestWindowStripProps) {
  const limitingYear =
    (limitingTicker
      ? tickerCoverage.find((c) => c.ticker === limitingTicker)?.first_date.slice(0, 4)
      : undefined) ?? startDate.slice(0, 4);

  return (
    <div className="mt-4 space-y-2.5 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3.5 py-3">
      <div className="flex flex-wrap items-center gap-2 text-xs">
        {limitingTicker && (
          <span className="rounded-full border border-amber-500/30 bg-amber-500/10 px-2.5 py-0.5 text-[11px] text-amber-200">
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

      {showPortfolioCoverage && tickerCoverage.length > 0 && (
        <div className="space-y-1.5 border-t border-slate-800/70 pt-2">
          <p className="text-[11px] text-slate-400">
            Holdings in{' '}
            {focusedPortfolioLabel ? (
              <strong className="font-medium text-slate-200">{focusedPortfolioLabel}</strong>
            ) : (
              'the active portfolio'
            )}{' '}
            (selected above) — earliest price history sets the backtest start date;{' '}
            <span className="font-mono text-amber-300">→</span> shows pre-launch proxy backfill.
          </p>
          <div className="flex flex-wrap items-center gap-1.5">
            {tickerCoverage.map((c) => (
              <span
                key={c.ticker}
                title={
                  c.proxy_ticker
                    ? `${c.ticker} priced via ${c.proxy_ticker} (${c.name ?? c.proxy_ticker}): ${c.first_date} to ${c.last_date} (${c.total_rows.toLocaleString()} daily bars)`
                    : `${c.name ?? c.ticker}: ${c.first_date} to ${c.last_date} (${c.total_rows.toLocaleString()} daily bars)`
                }
                className="inline-flex items-center gap-1 rounded-md border border-slate-800 bg-slate-950/80 px-2 py-0.5 font-mono text-[11px] text-slate-300"
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    c.origin === 'cache' ? 'bg-emerald-400' : 'bg-sky-400'
                  }`}
                />
                {c.ticker}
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
