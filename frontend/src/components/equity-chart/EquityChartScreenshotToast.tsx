import { AlertCircle, Check, Download, X } from 'lucide-react';
import { useEquityChart } from './EquityChartContext';

export function EquityChartScreenshotToast() {
  const { state, actions } = useEquityChart();
  const { screenshotNotice } = state;

  if (!screenshotNotice) return null;

  return (
    <div
      role={screenshotNotice.kind === 'error' ? 'alert' : 'status'}
      aria-live={screenshotNotice.kind === 'error' ? 'assertive' : 'polite'}
      className={`fixed right-5 bottom-5 z-50 flex max-w-sm items-start gap-3 rounded-xl border px-4 py-3 shadow-2xl backdrop-blur ${
        screenshotNotice.kind === 'error'
          ? 'border-rose-500/50 bg-slate-950/95 text-rose-200'
          : 'border-emerald-500/50 bg-slate-950/95 text-emerald-200'
      }`}
    >
      {screenshotNotice.kind === 'error' ? (
        <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-rose-400" />
      ) : screenshotNotice.kind === 'downloaded' ? (
        <Download className="mt-0.5 h-4 w-4 shrink-0 text-emerald-400" />
      ) : (
        <Check className="mt-0.5 h-4 w-4 shrink-0 text-emerald-400" />
      )}
      <div className="min-w-0 flex-1">
        <p className="text-xs font-semibold text-slate-100">{screenshotNotice.title}</p>
        <p className="mt-0.5 text-[11px] text-slate-400">{screenshotNotice.detail}</p>
      </div>
      <button
        type="button"
        onClick={actions.dismissScreenshotNotice}
        aria-label="Dismiss notification"
        className="rounded p-0.5 text-slate-500 transition hover:bg-slate-800 hover:text-slate-200"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}
