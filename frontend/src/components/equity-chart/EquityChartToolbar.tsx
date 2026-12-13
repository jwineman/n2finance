import { AlertCircle, Camera, Check, Download, Loader2 } from 'lucide-react';
import { formatCurrency } from '../../utils';
import { useEquityChart } from './EquityChartContext';

export function EquityChartToolbar() {
  const { state, actions } = useEquityChart();
  const {
    data,
    hidden,
    scale,
    showRebalances,
    activePortfolioKey,
    hasDca,
    dcaMode,
    showDcaDollars,
    sourceRebalanceCount,
    sourceRebalanceDates,
    screenshotStatus,
  } = state;

  return (
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div>
        <h3 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
          {showDcaDollars
            ? 'Money-Weighted Dollar Wealth'
            : `Growth of ${formatCurrency(data.initial_capital, 0)}`}
        </h3>
        <p className="mt-0.5 text-xs text-slate-400">
          {showDcaDollars
            ? 'Actual account dollar value including scheduled contributions/withdrawals'
            : 'Daily time-weighted total-return equity curve'}
        </p>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={screenshotStatus === 'copying'}
          onClick={() => void actions.handleCopyScreenshot()}
          aria-label="Copy chart screenshot"
          title="Copy screenshot of chart with axes to clipboard"
          className={`inline-flex cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs font-medium transition active:scale-95 disabled:cursor-wait disabled:opacity-75 ${
            screenshotStatus === 'copied' || screenshotStatus === 'downloaded'
              ? 'border-emerald-500/50 bg-emerald-500/15 text-emerald-300'
              : screenshotStatus === 'error'
                ? 'border-rose-500/50 bg-rose-500/15 text-rose-300'
                : 'border-slate-700/80 bg-slate-800/60 text-slate-300 hover:border-slate-600 hover:text-white'
          }`}
        >
          {screenshotStatus === 'copying' ? (
            <>
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              Copying…
            </>
          ) : screenshotStatus === 'copied' ? (
            <>
              <Check className="h-3.5 w-3.5" />
              Copied
            </>
          ) : screenshotStatus === 'downloaded' ? (
            <>
              <Download className="h-3.5 w-3.5" />
              Saved PNG
            </>
          ) : screenshotStatus === 'error' ? (
            <>
              <AlertCircle className="h-3.5 w-3.5" />
              Failed
            </>
          ) : (
            <>
              <Camera className="h-3.5 w-3.5" />
              Screenshot
            </>
          )}
        </button>

        {!hidden[activePortfolioKey] &&
          sourceRebalanceCount > 0 &&
          sourceRebalanceDates.length <= 45 && (
            <button
              type="button"
              onClick={actions.onToggleRebalances}
              className={`rounded-lg border px-2.5 py-1 text-xs font-medium transition ${
                showRebalances
                  ? 'border-emerald-500/40 bg-emerald-500/10 text-emerald-300'
                  : 'border-slate-700/80 bg-slate-800/60 text-slate-400 hover:text-slate-200'
              }`}
              title="Show vertical markers on rebalance dates"
            >
              Rebalance Ticks ({sourceRebalanceCount})
            </button>
          )}
        {hasDca && actions.onChangeDcaMode && (
          <div
            role="group"
            aria-label="DCA display mode"
            className="inline-flex items-center rounded-lg border border-emerald-500/40 bg-slate-950/70 p-0.5 text-xs"
          >
            <div className="group relative inline-flex items-center">
              <button
                type="button"
                aria-pressed={dcaMode === 'dollar'}
                aria-describedby="money-weighted-tooltip"
                onClick={() => actions.onChangeDcaMode?.('dollar')}
                className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition ${
                  dcaMode === 'dollar'
                    ? 'bg-emerald-500/20 text-emerald-300'
                    : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                Money-Weighted
              </button>
              <span
                id="money-weighted-tooltip"
                role="tooltip"
                className="pointer-events-none invisible absolute top-full right-0 z-40 mt-2 w-64 rounded-xl border border-slate-700/90 bg-slate-950/95 p-2.5 text-left font-sans text-[11px] leading-relaxed font-normal text-slate-200 opacity-0 shadow-2xl transition group-hover:visible group-hover:opacity-100 group-focus-within:visible group-focus-within:opacity-100"
              >
                <strong className="font-semibold text-emerald-300">Money-Weighted:</strong> Shows
                actual portfolio dollar value including all scheduled DCA deposits and withdrawals,
                alongside your Net Invested cost basis.
              </span>
            </div>
            <div className="group relative inline-flex items-center">
              <button
                type="button"
                aria-pressed={dcaMode === 'twr'}
                aria-describedby="time-weighted-tooltip"
                onClick={() => actions.onChangeDcaMode?.('twr')}
                className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition ${
                  dcaMode === 'twr'
                    ? 'bg-emerald-500/20 text-emerald-300'
                    : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                Time-Weighted
              </button>
              <span
                id="time-weighted-tooltip"
                role="tooltip"
                className="pointer-events-none invisible absolute top-full right-0 z-40 mt-2 w-64 rounded-xl border border-slate-700/90 bg-slate-950/95 p-2.5 text-left font-sans text-[11px] leading-relaxed font-normal text-slate-200 opacity-0 shadow-2xl transition group-hover:visible group-hover:opacity-100 group-focus-within:visible group-focus-within:opacity-100"
              >
                <strong className="font-semibold text-emerald-300">Time-Weighted:</strong> Strips
                out external deposits and withdrawals to show pure per-dollar performance (Growth of{' '}
                {formatCurrency(data.initial_capital, 0)}), so every trading day counts equally
                regardless of account size.
              </span>
            </div>
          </div>
        )}
        <div
          role="group"
          aria-label="Chart Y-axis scale"
          className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950/70 p-0.5 text-xs"
        >
          <button
            type="button"
            aria-pressed={scale === 'linear'}
            onClick={() => actions.onChangeScale('linear')}
            className={`rounded-md px-2.5 py-1 font-medium transition ${
              scale === 'linear'
                ? 'bg-slate-800 text-slate-100'
                : 'text-slate-400 hover:text-slate-200'
            }`}
          >
            Linear
          </button>
          <button
            type="button"
            aria-pressed={scale === 'log'}
            onClick={() => actions.onChangeScale('log')}
            className={`rounded-md px-2.5 py-1 font-medium transition ${
              scale === 'log'
                ? 'bg-slate-800 text-slate-100'
                : 'text-slate-400 hover:text-slate-200'
            }`}
          >
            Log
          </button>
        </div>
      </div>
    </div>
  );
}
