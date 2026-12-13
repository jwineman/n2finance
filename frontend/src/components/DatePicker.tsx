import { useEffect, useMemo, useRef, useState } from 'react';
import { Calendar, ChevronLeft, ChevronRight } from 'lucide-react';
import { ISO_DATE_PATTERN } from '../utils';

const MONTH_NAMES = [
  'January',
  'February',
  'March',
  'April',
  'May',
  'June',
  'July',
  'August',
  'September',
  'October',
  'November',
  'December',
] as const;

const WEEKDAY_LABELS = ['Su', 'Mo', 'Tu', 'We', 'Th', 'Fr', 'Sa'] as const;

interface DatePickerProps {
  readonly value: string;
  readonly onChange: (isoDate: string) => void;
  readonly min?: string;
  readonly max?: string;
  readonly placeholder?: string;
  readonly 'aria-label': string;
  readonly align?: 'left' | 'right';
  readonly className?: string;
}

function parseIsoParts(iso?: string): { year: number; month: number; day: number } | null {
  if (!iso || !ISO_DATE_PATTERN.test(iso)) return null;
  const [y, m, d] = iso.split('-').map(Number);
  return { year: y, month: m - 1, day: d };
}

function formatIsoDate(year: number, month: number, day: number): string {
  const m = String(month + 1).padStart(2, '0');
  const d = String(day).padStart(2, '0');
  return `${year}-${m}-${d}`;
}

function getTodayIsoUtc(): string {
  const now = new Date();
  return formatIsoDate(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate());
}

export function DatePicker({
  value,
  onChange,
  min,
  max,
  placeholder = 'YYYY-MM-DD',
  'aria-label': ariaLabel,
  align = 'left',
  className = '',
}: DatePickerProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);

  const todayIso = useMemo(() => getTodayIsoUtc(), []);
  const initialAnchor = parseIsoParts(value) ?? parseIsoParts(max) ?? parseIsoParts(todayIso)!;

  const [viewYear, setViewYear] = useState(initialAnchor.year);
  const [viewMonth, setViewMonth] = useState(initialAnchor.month);

  const validMin = min && ISO_DATE_PATTERN.test(min) ? min : undefined;
  const validMax = max && ISO_DATE_PATTERN.test(max) ? max : undefined;

  const yearOptions = useMemo(() => {
    const currentYear = new Date().getUTCFullYear();
    const minYear = Math.min(parseIsoParts(validMin)?.year ?? 1970, viewYear);
    const maxYear = Math.max(parseIsoParts(validMax)?.year ?? currentYear + 1, viewYear);
    const years: number[] = [];
    for (let y = minYear; y <= maxYear; y++) {
      years.push(y);
    }
    return years;
  }, [validMin, validMax, viewYear]);

  useEffect(() => {
    if (!open) return;

    const handleMouseDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setOpen(false);
      }
    };

    document.addEventListener('mousedown', handleMouseDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handleMouseDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [open]);

  const handleToggle = () => {
    if (!open) {
      const anchor = parseIsoParts(value) ?? parseIsoParts(validMax) ?? parseIsoParts(todayIso)!;
      setViewYear(anchor.year);
      setViewMonth(anchor.month);
    }
    setOpen((prev) => !prev);
  };

  const shiftMonth = (delta: number) => {
    const shifted = new Date(Date.UTC(viewYear, viewMonth + delta, 1));
    setViewYear(shifted.getUTCFullYear());
    setViewMonth(shifted.getUTCMonth());
  };

  const firstWeekday = new Date(Date.UTC(viewYear, viewMonth, 1)).getUTCDay();
  const daysInMonth = new Date(Date.UTC(viewYear, viewMonth + 1, 0)).getUTCDate();

  const calendarCells: (number | null)[] = [];
  for (let i = 0; i < firstWeekday; i++) {
    calendarCells.push(null);
  }
  for (let day = 1; day <= daysInMonth; day++) {
    calendarCells.push(day);
  }

  return (
    <div ref={containerRef} className="relative inline-block">
      <button
        type="button"
        aria-label={ariaLabel}
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={handleToggle}
        className={`inline-flex items-center gap-1.5 rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1 font-mono text-[11px] tabular-nums transition hover:border-slate-600 focus:border-emerald-500 focus:outline-none ${
          value ? 'text-slate-200' : 'text-slate-500'
        } ${className}`}
      >
        <Calendar className="h-3.5 w-3.5 shrink-0 text-slate-400" />
        <span>{value || placeholder}</span>
      </button>

      {open && (
        <div
          role="dialog"
          aria-label={`${ariaLabel} calendar`}
          className={`absolute top-full z-50 mt-1.5 w-64 rounded-xl border border-slate-700/80 bg-slate-900 p-2.5 shadow-2xl shadow-black/60 ${
            align === 'right' ? 'right-0' : 'left-0'
          }`}
        >
          <div className="mb-2 flex items-center justify-between gap-1">
            <button
              type="button"
              aria-label="Previous month"
              onClick={() => shiftMonth(-1)}
              className="rounded-md p-1 text-slate-400 transition hover:bg-slate-800 hover:text-slate-100"
            >
              <ChevronLeft className="h-4 w-4" />
            </button>

            <div className="flex items-center gap-1">
              <select
                aria-label="Month"
                value={viewMonth}
                onChange={(e) => setViewMonth(Number(e.target.value))}
                className="rounded-md border border-slate-700/80 bg-slate-950 px-1.5 py-0.5 text-[11px] font-medium text-slate-200 focus:border-emerald-500 focus:outline-none"
              >
                {MONTH_NAMES.map((name, idx) => (
                  <option key={name} value={idx}>
                    {name}
                  </option>
                ))}
              </select>

              <select
                aria-label="Year"
                value={viewYear}
                onChange={(e) => setViewYear(Number(e.target.value))}
                className="rounded-md border border-slate-700/80 bg-slate-950 px-1.5 py-0.5 font-mono text-[11px] font-medium text-slate-200 focus:border-emerald-500 focus:outline-none"
              >
                {yearOptions.map((y) => (
                  <option key={y} value={y}>
                    {y}
                  </option>
                ))}
              </select>
            </div>

            <button
              type="button"
              aria-label="Next month"
              onClick={() => shiftMonth(1)}
              className="rounded-md p-1 text-slate-400 transition hover:bg-slate-800 hover:text-slate-100"
            >
              <ChevronRight className="h-4 w-4" />
            </button>
          </div>

          <div className="mb-1 grid grid-cols-7 gap-0.5 text-center">
            {WEEKDAY_LABELS.map((label) => (
              <span key={label} className="py-0.5 text-[10px] font-semibold text-slate-500">
                {label}
              </span>
            ))}
          </div>

          <div className="grid grid-cols-7 gap-0.5">
            {calendarCells.map((day, index) => {
              if (day === null) {
                return <span key={`empty-${index}`} className="h-7" />;
              }

              const iso = formatIsoDate(viewYear, viewMonth, day);
              const isDisabled =
                (validMin !== undefined && iso < validMin) ||
                (validMax !== undefined && iso > validMax);
              const isSelected = iso === value;
              const isToday = iso === todayIso;

              return (
                <button
                  key={iso}
                  type="button"
                  aria-label={iso}
                  disabled={isDisabled}
                  onClick={() => {
                    onChange(iso);
                    setOpen(false);
                  }}
                  className={`h-7 rounded-md font-mono text-[11px] tabular-nums transition ${
                    isSelected
                      ? 'bg-emerald-500 font-semibold text-slate-950'
                      : isDisabled
                        ? 'cursor-not-allowed text-slate-600'
                        : isToday
                          ? 'text-slate-100 ring-1 ring-slate-600 hover:bg-slate-800'
                          : 'text-slate-200 hover:bg-slate-800'
                  }`}
                >
                  {day}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
