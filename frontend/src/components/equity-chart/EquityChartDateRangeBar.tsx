import { Calendar, RotateCcw } from 'lucide-react';
import { ISO_DATE_PATTERN } from '../../utils';
import { useEquityChart } from './EquityChartContext';

type DateRangePreset = 'YTD' | '1Y' | '3Y' | '5Y' | '10Y' | 'MAX';

const DATE_RANGE_PRESETS: readonly DateRangePreset[] = ['YTD', '1Y', '3Y', '5Y', '10Y', 'MAX'];

function computePresetStartDate(preset: DateRangePreset, maxDate: string): string {
  if (preset === 'MAX' || !ISO_DATE_PATTERN.test(maxDate)) return '';
  const [yStr, mStr, dStr] = maxDate.split('-');
  const year = Number(yStr);
  const month = Number(mStr);
  const day = Number(dStr);
  if (preset === 'YTD') {
    return `${year}-01-01`;
  }
  const yearsBack =
    preset === '1Y' ? 1 : preset === '3Y' ? 3 : preset === '5Y' ? 5 : 10;
  const target = new Date(Date.UTC(year - yearsBack, month - 1, day));
  const ty = target.getUTCFullYear();
  const tm = String(target.getUTCMonth() + 1).padStart(2, '0');
  const td = String(target.getUTCDate()).padStart(2, '0');
  return `${ty}-${tm}-${td}`;
}

export function EquityChartDateRangeBar() {
  const { state, actions } = useEquityChart();
  const { data, dateRange, availableDateBounds } = state;
  const { onChangeDateRange } = actions;

  if (!onChangeDateRange) return null;

  return (
    <div
      role="group"
      aria-label="Chart date range"
      className="mt-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3 py-2"
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="mr-1 inline-flex items-center gap-1 text-[11px] font-medium text-slate-400">
          <Calendar className="h-3.5 w-3.5 text-slate-500" />
          Range
        </span>
        {DATE_RANGE_PRESETS.map((preset) => {
          const anchorMax = availableDateBounds?.maxDate ?? data.end_date;
          const presetStart = computePresetStartDate(preset, anchorMax);
          const isActive =
            preset === 'MAX'
              ? !dateRange?.startDate && !dateRange?.endDate
              : dateRange?.startDate === presetStart && !dateRange?.endDate;
          return (
            <button
              key={preset}
              type="button"
              aria-pressed={isActive}
              onClick={() =>
                onChangeDateRange(
                  preset === 'MAX'
                    ? { startDate: '', endDate: '' }
                    : { startDate: presetStart, endDate: '' }
                )
              }
              className={`rounded-md border px-2 py-0.5 font-mono text-[11px] font-medium transition ${
                isActive
                  ? 'border-emerald-500/50 bg-emerald-500/20 text-emerald-300'
                  : 'border-slate-800 bg-slate-900/70 text-slate-400 hover:border-slate-700 hover:text-slate-200'
              }`}
            >
              {preset}
            </button>
          );
        })}
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <label className="inline-flex items-center gap-1.5 text-[11px] text-slate-400">
          <span>From</span>
          <input
            type="date"
            aria-label="Chart start date"
            min={availableDateBounds?.minDate ?? data.start_date}
            max={dateRange?.endDate || availableDateBounds?.maxDate || data.end_date}
            value={dateRange?.startDate || data.start_date}
            onChange={(e) =>
              onChangeDateRange({
                startDate: e.target.value,
                endDate: dateRange?.endDate ?? '',
              })
            }
            className="rounded-lg border border-slate-700/80 bg-slate-950 px-2 py-1 font-mono text-[11px] text-slate-200 focus:border-emerald-500 focus:outline-none"
          />
        </label>
        <label className="inline-flex items-center gap-1.5 text-[11px] text-slate-400">
          <span>To</span>
          <input
            type="date"
            aria-label="Chart end date"
            min={dateRange?.startDate || availableDateBounds?.minDate || data.start_date}
            max={availableDateBounds?.maxDate ?? data.end_date}
            value={dateRange?.endDate || data.end_date}
            onChange={(e) =>
              onChangeDateRange({
                startDate: dateRange?.startDate ?? '',
                endDate: e.target.value,
              })
            }
            className="rounded-lg border border-slate-700/80 bg-slate-950 px-2 py-1 font-mono text-[11px] text-slate-200 focus:border-emerald-500 focus:outline-none"
          />
        </label>
        {(dateRange?.startDate || dateRange?.endDate) && (
          <button
            type="button"
            onClick={() => onChangeDateRange({ startDate: '', endDate: '' })}
            className="inline-flex items-center gap-1 rounded-lg border border-slate-700/80 bg-slate-900 px-2 py-1 text-[11px] font-medium text-slate-300 transition hover:border-slate-600 hover:text-white"
            title="Reset to full available date range"
          >
            <RotateCcw className="h-3 w-3" />
            Reset
          </button>
        )}
        <span className="tabular-nums text-[11px] text-slate-400">
          {data.series.length.toLocaleString()}{' '}
          {data.series.length === 1 ? 'trading day' : 'trading days'} ({data.years.toFixed(2)} yrs)
        </span>
      </div>
    </div>
  );
}
