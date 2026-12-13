import { X } from 'lucide-react';
import { useEquityChart } from './EquityChartContext';

export function EquityChartSeriesPills() {
  const { state, actions } = useEquityChart();
  const { seriesMeta, hidden } = state;

  return (
    <div
      role="group"
      aria-label="Chart series toggles"
      className="mt-3 flex flex-wrap gap-2"
    >
      {seriesMeta.map((s) => {
        const isHidden = Boolean(hidden[s.key]);
        if (s.isCustomBacktest && actions.onRemoveBacktest) {
          return (
            <div
              key={s.key}
              className={`inline-flex max-w-full items-center rounded-full border font-mono text-xs transition ${
                isHidden
                  ? 'border-slate-800 bg-slate-950/40 text-slate-600'
                  : 'border-emerald-500/40 bg-slate-950/70 text-slate-200 hover:border-emerald-400/60'
              }`}
            >
              <button
                type="button"
                aria-pressed={!isHidden}
                onClick={() => actions.onToggleSeries(s.key)}
                className={`inline-flex min-w-0 items-center gap-1.5 py-1 pr-1.5 pl-2.5 ${
                  isHidden ? 'line-through' : ''
                }`}
              >
                <span
                  className="h-2 w-2 shrink-0 rounded-full"
                  style={{ backgroundColor: isHidden ? '#475569' : s.color }}
                />
                <span className="truncate">{s.label}</span>
              </button>
              <button
                type="button"
                onClick={() => actions.onRemoveBacktest?.(s.key)}
                aria-label={`Remove ${s.label}`}
                title={`Remove backtest ${s.label}`}
                className="mr-1 flex h-4 w-4 shrink-0 items-center justify-center rounded-full text-slate-500 transition hover:bg-rose-500/20 hover:text-rose-300"
              >
                <X className="h-2.5 w-2.5" />
              </button>
            </div>
          );
        }

        return (
          <button
            key={s.key}
            type="button"
            aria-pressed={!isHidden}
            onClick={() => actions.onToggleSeries(s.key)}
            className={`inline-flex max-w-full items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-xs transition ${
              isHidden
                ? 'border-slate-800 bg-slate-950/40 text-slate-600 line-through'
                : 'border-slate-700/80 bg-slate-950/70 text-slate-200 hover:border-slate-600'
            }`}
          >
            <span
              className="h-2 w-2 shrink-0 rounded-full"
              style={{ backgroundColor: isHidden ? '#475569' : s.color }}
            />
            <span className="truncate">{s.label}</span>
          </button>
        );
      })}
    </div>
  );
}
