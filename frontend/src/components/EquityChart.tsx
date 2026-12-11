import {
  AlertCircle,
  Calendar,
  Camera,
  Check,
  Download,
  Filter,
  Loader2,
  MapPin,
  RotateCcw,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  CartesianGrid,
  Line,
  LineChart,
  ReferenceArea,
  ReferenceDot,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import { copyChartScreenshot, type ScreenshotResult } from '../lib/chartScreenshot';
import type { ChartScale } from '../lib/chartUrlState';
import {
  buildTrendRegimeBands,
  classifyEventPin,
  classifyStrategyVisualKind,
  EVENT_PIN_HEX,
  formatRebalanceTriggersSummary,
  TREND_REGIME_HEX,
  type RebalanceChartMarkers,
  type RebalanceStrategyFilterOption,
} from '../lib/rebalanceEvents';
import type { CommonBacktestView, DcaSummary, RebalanceEvent } from '../types';
import { benchmarkSeriesColor, formatCurrency, formatPct } from '../utils';

export type DcaChartMode = 'dollar' | 'twr';

export interface ChartDateRangeValue {
  startDate: string;
  endDate: string;
}

export interface ChartStrategyFilter {
  options: readonly RebalanceStrategyFilterOption[];
  totalEvents: number;
  selected: string | null;
  onSelect: (strategy: string | null) => void;
}

interface EquityChartProps {
  data: CommonBacktestView;
  hidden: Record<string, boolean>;
  onToggleSeries: (key: string) => void;
  scale: ChartScale;
  onChangeScale: (next: ChartScale) => void;
  showRebalances: boolean;
  onToggleRebalances: () => void;
  activePortfolioKey?: string;
  onRemoveBacktest?: (id: string) => void;
  onRemoveBenchmark?: (ticker: string) => void;
  dcaSummary?: DcaSummary;
  dcaMode?: DcaChartMode;
  onChangeDcaMode?: (mode: DcaChartMode) => void;
  dcaSeriesKey?: string;
  dateRange?: ChartDateRangeValue;
  availableDateBounds?: { minDate: string; maxDate: string };
  onChangeDateRange?: (next: ChartDateRangeValue) => void;
  strategyFilter?: ChartStrategyFilter;
  rebalanceMarkers?: RebalanceChartMarkers;
  onRemoveSelectedEvent?: (date: string) => void;
  onClearSelectedEvents?: () => void;
  onClearStrategyFilter?: () => void;
  onClearTradeFilter?: () => void;
  onChangeTickerFilter?: (ticker: string | null) => void;
  className?: string;
  children?: ReactNode;
}

interface EquityPlotRow {
  date: string;
  portfolio?: number;
  rebalanced: boolean;
  [key: string]: string | number | boolean | undefined;
}

type DateRangePreset = 'YTD' | '1Y' | '3Y' | '5Y' | '10Y' | 'MAX';

const DATE_RANGE_PRESETS: readonly DateRangePreset[] = ['YTD', '1Y', '3Y', '5Y', '10Y', 'MAX'];

function computePresetStartDate(preset: DateRangePreset, maxDate: string): string {
  if (preset === 'MAX' || !/^\d{4}-\d{2}-\d{2}$/.test(maxDate)) return '';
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

interface TooltipPayloadEntry {
  dataKey?: string | number;
  name?: string | number;
  value?: number | string;
  color?: string;
  payload?: EquityPlotRow;
}

interface EquityTooltipProps {
  active?: boolean;
  payload?: readonly TooltipPayloadEntry[];
  label?: string | number;
  initialCapital: number;
  rebalanceEventByDate?: ReadonlyMap<string, RebalanceEvent>;
}

function EquityTooltip({
  active,
  payload,
  label,
  initialCapital,
  rebalanceEventByDate,
}: EquityTooltipProps) {
  if (!active || !payload || payload.length === 0) return null;
  const point = payload[0]?.payload;
  const dateKey = String(label ?? '');
  const matchedEvent = rebalanceEventByDate?.get(dateKey);
  const sorted = [...payload]
    .filter((p) => typeof p.value === 'number')
    .sort((a, b) => Number(b.value) - Number(a.value));

  return (
    <div className="min-w-[230px] rounded-xl border border-slate-700/90 bg-slate-950/95 p-3 shadow-2xl backdrop-blur">
      <div className="mb-2 flex items-center justify-between gap-2 border-b border-slate-800 pb-1.5">
        <span className="font-mono text-xs font-semibold text-slate-200">{dateKey}</span>
        {matchedEvent ? (
          <span className="max-w-[180px] truncate rounded bg-amber-500/20 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-amber-300">
            {formatRebalanceTriggersSummary(matchedEvent.triggers)}
          </span>
        ) : point?.rebalanced ? (
          <span className="rounded bg-emerald-500/20 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-300">
            Rebalanced
          </span>
        ) : null}
      </div>
      <div className="space-y-1.5">
        {sorted.map((entry) => {
          const val = Number(entry.value);
          const ret = val / initialCapital - 1;
          return (
            <div
              key={String(entry.dataKey)}
              className="flex items-center justify-between gap-4 text-xs"
            >
              <span className="flex items-center gap-1.5 font-mono text-slate-300">
                <span
                  className="h-2 w-2 rounded-full"
                  style={{ backgroundColor: entry.color }}
                />
                {String(entry.name)}
              </span>
              <span className="tabular-nums font-mono font-medium text-slate-100">
                {formatCurrency(val, 0)}{' '}
                <span className={ret >= 0 ? 'text-emerald-400' : 'text-rose-400'}>
                  ({formatPct(ret, 1, true)})
                </span>
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

type ScreenshotStatus = 'idle' | 'copying' | ScreenshotResult | 'error';

interface ScreenshotNotice {
  kind: ScreenshotResult | 'error';
  title: string;
  detail: string;
}

export function EquityChart({
  data,
  hidden,
  onToggleSeries,
  scale,
  onChangeScale,
  showRebalances,
  onToggleRebalances,
  activePortfolioKey = '',
  onRemoveBacktest,
  onRemoveBenchmark,
  dcaSummary,
  dcaMode = 'dollar',
  onChangeDcaMode,
  dcaSeriesKey,
  dateRange,
  availableDateBounds,
  onChangeDateRange,
  strategyFilter,
  rebalanceMarkers,
  onRemoveSelectedEvent,
  onClearSelectedEvents,
  onClearStrategyFilter,
  onClearTradeFilter,
  onChangeTickerFilter,
  className = 'rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30',
  children,
}: EquityChartProps) {
  const [screenshotStatus, setScreenshotStatus] = useState<ScreenshotStatus>('idle');
  const [screenshotNotice, setScreenshotNotice] = useState<ScreenshotNotice | null>(null);
  const screenshotTimerRef = useRef<number | null>(null);
  const chartContainerRef = useRef<HTMLDivElement>(null);
  const hasDca = Boolean(dcaSummary);
  const showDcaDollars = hasDca && dcaMode === 'dollar';

  useEffect(() => {
    return () => {
      if (screenshotTimerRef.current !== null) {
        window.clearTimeout(screenshotTimerRef.current);
      }
    };
  }, []);

  const dismissScreenshotNotice = () => {
    if (screenshotTimerRef.current !== null) {
      window.clearTimeout(screenshotTimerRef.current);
      screenshotTimerRef.current = null;
    }
    setScreenshotNotice(null);
    setScreenshotStatus('idle');
  };

  const handleCopyScreenshot = async () => {
    const container = chartContainerRef.current;
    if (!container || screenshotStatus === 'copying') return;

    if (screenshotTimerRef.current !== null) {
      window.clearTimeout(screenshotTimerRef.current);
      screenshotTimerRef.current = null;
    }

    setScreenshotStatus('copying');
    try {
      const visibleLegend = seriesMeta
        .filter((s) => !hidden[s.key])
        .map((s) => ({ label: s.label, color: s.color }));
      const outcome = await copyChartScreenshot(container, {
        title: showDcaDollars
          ? 'Money-Weighted Dollar Wealth'
          : `Growth of ${formatCurrency(data.initial_capital, 0)}`,
        subtitle: `${data.start_date} → ${data.end_date} · ${scale === 'log' ? 'Log' : 'Linear'} scale`,
        legend: visibleLegend,
      });
      setScreenshotStatus(outcome);
      setScreenshotNotice(
        outcome === 'copied'
          ? {
              kind: 'copied',
              title: 'Chart screenshot copied to clipboard',
              detail: 'Ready to paste as a PNG image.',
            }
          : {
              kind: 'downloaded',
              title: 'Chart screenshot saved as PNG',
              detail: 'Clipboard image access was unavailable, so the image was downloaded.',
            }
      );
      screenshotTimerRef.current = window.setTimeout(() => {
        setScreenshotStatus('idle');
        setScreenshotNotice(null);
        screenshotTimerRef.current = null;
      }, 3500);
    } catch (err) {
      setScreenshotStatus('error');
      setScreenshotNotice({
        kind: 'error',
        title: 'Could not copy chart screenshot',
        detail:
          err instanceof Error && err.message
            ? err.message
            : 'Please try again after the chart finishes rendering.',
      });
      screenshotTimerRef.current = window.setTimeout(() => {
        setScreenshotStatus('idle');
        setScreenshotNotice(null);
        screenshotTimerRef.current = null;
      }, 4000);
    }
  };

  const seriesMeta = useMemo(() => {
    let customBenchIdx = 0;
    return data.entries.map((entry) => ({
      key: entry.ticker,
      label: entry.label,
      color:
        entry.kind === 'backtest'
          ? entry.color
          : benchmarkSeriesColor(entry.ticker, customBenchIdx++),
      isCustomBacktest: entry.kind === 'backtest',
    }));
  }, [data]);

  const sourceRebalanceDates = useMemo(
    () => data.activeRebalanceDates ?? [],
    [data.activeRebalanceDates]
  );
  const sourceRebalanceCount = data.activeRebalanceCount ?? sourceRebalanceDates.length;

  const strategyVisualKind = rebalanceMarkers?.strategyVisualKind ?? 'discrete';
  const tradeSide = rebalanceMarkers?.tradeSide ?? 'all';
  const tickerFilter = rebalanceMarkers?.ticker ?? null;
  const hasActiveTradeFilter = tradeSide !== 'all' || tickerFilter !== null;
  const isContinuousStrategy =
    strategyVisualKind === 'vol_targeting' || strategyVisualKind === 'risk_parity';
  const isTrendStrategy = strategyVisualKind === 'trend_following';
  const telemetry = useMemo(() => rebalanceMarkers?.telemetry ?? [], [rebalanceMarkers?.telemetry]);

  const selectedRebalanceEvents = useMemo(
    () => rebalanceMarkers?.selectedEvents ?? [],
    [rebalanceMarkers?.selectedEvents]
  );
  const selectedRebalanceDateSet = useMemo(
    () => new Set(selectedRebalanceEvents.map((ev) => ev.date)),
    [selectedRebalanceEvents]
  );

  const showTrendShading = isTrendStrategy && telemetry.length > 0;

  // Plot discrete vertical markers for discrete strategies or Buy/Sell/Ticker trade filters.
  // Pure Trend Following uses continuous green/yellow/red background shading from full-range
  // telemetry (avoiding barcode walls of dashed lines); Buy/Sell filters still plot pins on top.
  const eventOverlayEvents = useMemo(() => {
    if (!rebalanceMarkers) return [];
    if (tradeSide !== 'all') return rebalanceMarkers.events;
    if (showTrendShading) return [];
    if (hasActiveTradeFilter) return rebalanceMarkers.events;
    if (rebalanceMarkers.strategyLabel && !isContinuousStrategy) return rebalanceMarkers.events;
    return [];
  }, [rebalanceMarkers, tradeSide, showTrendShading, hasActiveTradeFilter, isContinuousStrategy]);

  const rebalanceEventByDate = useMemo(() => {
    const map = new Map<string, RebalanceEvent>();
    for (const ev of rebalanceMarkers?.events ?? []) {
      map.set(ev.date, ev);
    }
    for (const ev of selectedRebalanceEvents) {
      map.set(ev.date, ev);
    }
    return map;
  }, [rebalanceMarkers, selectedRebalanceEvents]);

  const hasAnyActiveOverlay = Boolean(
    rebalanceMarkers?.strategyLabel || hasActiveTradeFilter || selectedRebalanceEvents.length > 0
  );

  const rebalanceDates = useMemo(() => {
    if (hidden[activePortfolioKey] || !showRebalances) return [];
    if (rebalanceMarkers?.strategyLabel || hasActiveTradeFilter) return [];
    if (sourceRebalanceDates.length > 45) return [];
    return sourceRebalanceDates;
  }, [
    sourceRebalanceDates,
    showRebalances,
    hidden,
    activePortfolioKey,
    rebalanceMarkers?.strategyLabel,
    hasActiveTradeFilter,
  ]);

  const pinnedDates = useMemo(() => {
    const dates = new Set<string>(rebalanceDates);
    for (const ev of eventOverlayEvents) dates.add(ev.date);
    for (const ev of selectedRebalanceEvents) dates.add(ev.date);
    if (showTrendShading) {
      for (const pt of telemetry) dates.add(pt.date);
    }
    return dates;
  }, [rebalanceDates, eventOverlayEvents, selectedRebalanceEvents, showTrendShading, telemetry]);

  const activeFilterObj = useMemo(
    () => ({
      strategy: rebalanceMarkers?.strategyLabel ?? null,
      tradeSide,
      ticker: tickerFilter,
    }),
    [rebalanceMarkers?.strategyLabel, tradeSide, tickerFilter]
  );

  const classifiedOverlayPins = useMemo(
    () =>
      eventOverlayEvents.map((ev) => ({
        event: ev,
        ...classifyEventPin(ev, activeFilterObj, telemetry),
      })),
    [eventOverlayEvents, activeFilterObj, telemetry]
  );

  const trendPinCounts = useMemo(() => {
    let full = 0;
    let half = 0;
    let zero = 0;
    for (const pin of classifiedOverlayPins) {
      if (pin.tone === 'green') full += 1;
      else if (pin.tone === 'yellow') half += 1;
      else if (pin.tone === 'red') zero += 1;
    }
    return { full, half, zero };
  }, [classifiedOverlayPins]);

  const chartData: EquityPlotRow[] = useMemo(() => {
    // Keep all points when <= 1400 trading days; otherwise preserve marker/rebalance dates + stride sample
    const raw = data.series;
    const stride = raw.length > 1400 ? Math.ceil(raw.length / 1000) : 1;
    const out: EquityPlotRow[] = [];
    for (let i = 0; i < raw.length; i++) {
      const p = raw[i];
      if (
        stride === 1 ||
        i === 0 ||
        i === raw.length - 1 ||
        p.rebalanced ||
        pinnedDates.has(p.date) ||
        i % stride === 0
      ) {
        const row: EquityPlotRow = {
          date: p.date,
          rebalanced: p.rebalanced || rebalanceEventByDate.has(p.date),
        };
        if (showDcaDollars && p.net_invested !== undefined) {
          row.__net_invested = p.net_invested;
        }
        for (const [k, v] of Object.entries(p.benchmarks)) {
          if (showDcaDollars) {
            if (dcaSeriesKey && k === dcaSeriesKey && p.portfolio_dca !== undefined) {
              row[k] = p.portfolio_dca;
            } else if (p.benchmarks_dca && p.benchmarks_dca[k] !== undefined) {
              row[k] = p.benchmarks_dca[k];
            } else {
              row[k] = v;
            }
          } else {
            row[k] = v;
          }
        }
        out.push(row);
      }
    }
    return out;
  }, [data.series, showDcaDollars, dcaSeriesKey, pinnedDates, rebalanceEventByDate]);

  const trendTickers = useMemo(() => {
    const set = new Set<string>();
    for (const pt of telemetry) {
      for (const ticker of Object.keys(pt.ticker_trend_exposure ?? {})) {
        set.add(ticker);
      }
    }
    return [...set].sort();
  }, [telemetry]);

  const trendRegimeSummary = useMemo(() => {
    if (!showTrendShading) {
      return { bands: [], fullPct: 0, halfPct: 0, cashPct: 0 };
    }
    return buildTrendRegimeBands(
      telemetry,
      chartData.map((row) => row.date),
      tickerFilter
    );
  }, [showTrendShading, telemetry, chartData, tickerFilter]);

  const chartRowByDate = useMemo(() => {
    const map = new Map<string, EquityPlotRow>();
    for (const row of chartData) {
      map.set(row.date, row);
    }
    return map;
  }, [chartData]);

  const getActiveYValue = (date: string): number | null => {
    if (!activePortfolioKey || hidden[activePortfolioKey]) return null;
    const row = chartRowByDate.get(date);
    const val = row?.[activePortfolioKey];
    return typeof val === 'number' && Number.isFinite(val) ? val : null;
  };

  return (
    <div className={className}>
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
            onClick={() => void handleCopyScreenshot()}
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
                onClick={onToggleRebalances}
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
          {hasDca && onChangeDcaMode && (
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
                  onClick={() => onChangeDcaMode('dollar')}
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
                  actual portfolio dollar value including all scheduled DCA deposits and
                  withdrawals, alongside your Net Invested cost basis.
                </span>
              </div>
              <div className="group relative inline-flex items-center">
                <button
                  type="button"
                  aria-pressed={dcaMode === 'twr'}
                  aria-describedby="time-weighted-tooltip"
                  onClick={() => onChangeDcaMode('twr')}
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
                  out external deposits and withdrawals to show pure per-dollar performance (Growth
                  of $10,000), so every trading day counts equally regardless of account size.
                </span>
              </div>
            </div>
          )}
          <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950/70 p-0.5 text-xs">
            <button
              type="button"
              onClick={() => onChangeScale('linear')}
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
              onClick={() => onChangeScale('log')}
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

      {/* Interactive Series Pills */}
      <div
        role="group"
        aria-label="Chart series toggles"
        className="mt-3 flex flex-wrap gap-2"
      >
        {seriesMeta.map((s) => {
          const isHidden = Boolean(hidden[s.key]);
          if (s.isCustomBacktest && onRemoveBacktest) {
            return (
              <div
                key={s.key}
                className={`inline-flex items-center rounded-full border font-mono text-xs transition ${
                  isHidden
                    ? 'border-slate-800 bg-slate-950/40 text-slate-600'
                    : 'border-emerald-500/40 bg-slate-950/70 text-slate-200 hover:border-emerald-400/60'
                }`}
              >
                <button
                  type="button"
                  aria-pressed={!isHidden}
                  onClick={() => onToggleSeries(s.key)}
                  className={`inline-flex items-center gap-1.5 py-1 pr-1.5 pl-2.5 ${
                    isHidden ? 'line-through' : ''
                  }`}
                >
                  <span
                    className="h-2 w-2 rounded-full"
                    style={{ backgroundColor: isHidden ? '#475569' : s.color }}
                  />
                  {s.label}
                </button>
                <button
                  type="button"
                  onClick={() => onRemoveBacktest(s.key)}
                  aria-label={`Remove ${s.label}`}
                  title={`Remove backtest ${s.label}`}
                  className="mr-1 flex h-4 w-4 items-center justify-center rounded-full text-slate-500 transition hover:bg-rose-500/20 hover:text-rose-300"
                >
                  <X className="h-2.5 w-2.5" />
                </button>
              </div>
            );
          }

          if (!s.isCustomBacktest && onRemoveBenchmark) {
            return (
              <div
                key={s.key}
                className={`inline-flex items-center rounded-full border font-mono text-xs transition ${
                  isHidden
                    ? 'border-slate-800 bg-slate-950/40 text-slate-600'
                    : 'border-slate-700/80 bg-slate-950/70 text-slate-200 hover:border-slate-600'
                }`}
              >
                <button
                  type="button"
                  aria-pressed={!isHidden}
                  onClick={() => onToggleSeries(s.key)}
                  className={`inline-flex items-center gap-1.5 py-1 pr-1.5 pl-2.5 ${
                    isHidden ? 'line-through' : ''
                  }`}
                >
                  <span
                    className="h-2 w-2 rounded-full"
                    style={{ backgroundColor: isHidden ? '#475569' : s.color }}
                  />
                  {s.label}
                </button>
                <button
                  type="button"
                  onClick={() => onRemoveBenchmark(s.key)}
                  aria-label={`Remove benchmark ${s.label}`}
                  title={`Remove benchmark ${s.label} from chart`}
                  className="mr-1 flex h-4 w-4 items-center justify-center rounded-full text-slate-500 transition hover:bg-rose-500/20 hover:text-rose-300"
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
              onClick={() => onToggleSeries(s.key)}
              className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-xs transition ${
                isHidden
                  ? 'border-slate-800 bg-slate-950/40 text-slate-600 line-through'
                  : 'border-slate-700/80 bg-slate-950/70 text-slate-200 hover:border-slate-600'
              }`}
            >
              <span
                className="h-2 w-2 rounded-full"
                style={{ backgroundColor: isHidden ? '#475569' : s.color }}
              />
              {s.label}
            </button>
          );
        })}
      </div>

      {/* Graph-level Date Range Filter */}
      {onChangeDateRange && (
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
              {data.series.length === 1 ? 'trading day' : 'trading days'} ({data.years.toFixed(2)}{' '}
              yrs)
            </span>
          </div>
        </div>
      )}

      {showDcaDollars && dcaSummary && (
        <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 rounded-xl border border-emerald-500/25 bg-emerald-500/5 px-3 py-2 font-mono text-[11px] text-slate-300">
          {dcaSummary.total_contributed > 0 && (
            <span>
              Contributed:{' '}
              <strong className="text-emerald-300">
                +{formatCurrency(dcaSummary.total_contributed, 0)}
              </strong>
            </span>
          )}
          {dcaSummary.total_withdrawn > 0 && (
            <span>
              Withdrawn:{' '}
              <strong className="text-amber-300">
                -{formatCurrency(dcaSummary.total_withdrawn, 0)}
              </strong>
            </span>
          )}
          <span>
            Net Invested:{' '}
            <strong className="text-slate-100">{formatCurrency(dcaSummary.net_invested, 0)}</strong>
          </span>
          <span>
            Ending Value:{' '}
            <strong className="text-emerald-200">
              {formatCurrency(dcaSummary.ending_value, 0)}
            </strong>
          </span>
          <span>
            Dollar Gain:{' '}
            <strong
              className={dcaSummary.dollar_gain >= 0 ? 'text-emerald-400' : 'text-rose-400'}
            >
              {dcaSummary.dollar_gain >= 0 ? '+' : ''}
              {formatCurrency(dcaSummary.dollar_gain, 0)}
            </strong>
          </span>
        </div>
      )}

      {(strategyFilter !== undefined || hasAnyActiveOverlay) && (
        <div
          role="region"
          aria-label="Active chart rebalance markers"
          className="mt-3 flex min-h-[42px] flex-wrap items-center justify-between gap-x-4 gap-y-2 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3 py-2 text-xs"
        >
          {/* Left: Strategy filter pills (always mounted when strategyFilter is provided; empty when no filterable strategies) */}
          <div className="flex flex-wrap items-center gap-2">
            {strategyFilter !== undefined ? (
              <>
                <span className="inline-flex items-center gap-1 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                  <Filter className="h-3 w-3 text-slate-500" aria-hidden="true" />
                  Strategy
                </span>
                {strategyFilter.options.length > 0 ? (
                  <div
                    role="group"
                    aria-label="Filter rebalance events by strategy"
                    className="flex flex-wrap items-center gap-1.5"
                  >
                    <button
                      type="button"
                      aria-pressed={strategyFilter.selected === null}
                      onClick={() => strategyFilter.onSelect(null)}
                      className={`rounded-full border px-2.5 py-0.5 font-mono text-[11px] font-medium transition ${
                        strategyFilter.selected === null
                          ? 'border-emerald-500/50 bg-emerald-500/20 text-emerald-300'
                          : 'border-slate-700/80 bg-slate-950/70 text-slate-400 hover:border-slate-600 hover:text-slate-200'
                      }`}
                    >
                      All ({strategyFilter.totalEvents})
                    </button>
                    {strategyFilter.options.map((opt) => {
                      const isSelectedStrategy = strategyFilter.selected === opt.strategy;
                      const visualKind = classifyStrategyVisualKind(opt.strategy);
                      const hint =
                        visualKind === 'trend_following'
                          ? 'Shade Trend allocation green (Full), yellow (Half), or red (Zero) on the graph and filter the rebalance log'
                          : `Pin all ${opt.strategy} rebalances on the graph and filter the rebalance log`;
                      const countSuffix =
                        isSelectedStrategy && visualKind !== 'trend_following'
                          ? `${opt.count} ${opt.count === 1 ? 'event' : 'events'}`
                          : String(opt.count);
                      return (
                        <span
                          key={opt.strategy}
                          className={`inline-flex items-center rounded-full border font-mono text-[11px] font-medium transition ${
                            isSelectedStrategy
                              ? 'border-sky-500/50 bg-sky-500/20 text-sky-200'
                              : 'border-slate-700/80 bg-slate-950/70 text-slate-300 hover:border-sky-500/40 hover:text-sky-200'
                          }`}
                        >
                          <button
                            type="button"
                            aria-pressed={isSelectedStrategy}
                            onClick={() =>
                              strategyFilter.onSelect(isSelectedStrategy ? null : opt.strategy)
                            }
                            title={
                              isSelectedStrategy
                                ? `Clear ${opt.strategy} chart overlay and filter`
                                : hint
                            }
                            className={`py-0.5 pl-2.5 ${isSelectedStrategy ? 'pr-1.5' : 'pr-2.5'}`}
                          >
                            {opt.strategy} ({countSuffix})
                          </button>
                          {isSelectedStrategy && (
                            <button
                              type="button"
                              onClick={() => {
                                if (onClearStrategyFilter) onClearStrategyFilter();
                                else strategyFilter.onSelect(null);
                              }}
                              aria-label="Clear strategy overlay"
                              title="Clear strategy filter overlay from chart"
                              className="mr-1 flex h-4 w-4 items-center justify-center rounded-full text-sky-300 transition hover:bg-sky-500/30 hover:text-white"
                            >
                              <X className="h-2.5 w-2.5" />
                            </button>
                          )}
                        </span>
                      );
                    })}
                  </div>
                ) : (
                  <span className="font-mono text-[11px] text-slate-600">—</span>
                )}
              </>
            ) : (
              rebalanceMarkers?.strategyLabel && (
                <span className="inline-flex items-center gap-1.5 rounded-full border border-sky-500/40 bg-sky-500/15 py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium text-sky-200">
                  <Filter className="h-3 w-3 text-sky-400" aria-hidden="true" />
                  <span>
                    {rebalanceMarkers.strategyLabel}
                    {strategyVisualKind === 'vol_targeting'
                      ? ' · Gross Exposure chart'
                      : strategyVisualKind === 'risk_parity'
                        ? ' · Portfolio Weights chart'
                        : showTrendShading
                          ? ' · Allocation shading'
                          : ` (${eventOverlayEvents.length} ${eventOverlayEvents.length === 1 ? 'event' : 'events'})`}
                  </span>
                  {onClearStrategyFilter && (
                    <button
                      type="button"
                      onClick={onClearStrategyFilter}
                      aria-label="Clear strategy overlay"
                      title="Clear strategy filter overlay from chart"
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full text-sky-300 transition hover:bg-sky-500/30 hover:text-white"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              )
            )}
          </div>

          {/* Right: Trend shading switcher & legend (greyed out when inactive so height stays fixed) */}
          {showTrendShading && trendRegimeSummary.bands.length > 0 ? (
            <span className="inline-flex flex-wrap items-center gap-2 rounded-full border border-slate-700/80 bg-slate-900/90 px-2.5 py-0.5 font-mono text-[10px] text-slate-300">
              <span className="text-slate-400">
                Trend shading ({tickerFilter ?? 'Portfolio'}):
              </span>
              {trendTickers.length > 1 && onChangeTickerFilter && (
                <span
                  role="group"
                  aria-label="Trend shading asset selector"
                  className="inline-flex items-center gap-0.5 rounded-md border border-slate-700/70 bg-slate-950/90 p-0.5"
                >
                  <button
                    type="button"
                    aria-pressed={tickerFilter === null}
                    onClick={() => onChangeTickerFilter(null)}
                    className={`rounded px-1.5 py-0.5 text-[10px] font-medium transition ${
                      tickerFilter === null
                        ? 'bg-sky-500/25 text-sky-200'
                        : 'text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    Portfolio
                  </button>
                  {trendTickers.map((t) => (
                    <button
                      key={t}
                      type="button"
                      aria-pressed={tickerFilter === t}
                      onClick={() => onChangeTickerFilter(t)}
                      className={`rounded px-1.5 py-0.5 text-[10px] font-medium transition ${
                        tickerFilter === t
                          ? 'bg-sky-500/25 text-sky-200'
                          : 'text-slate-400 hover:text-slate-200'
                      }`}
                    >
                      {t}
                    </button>
                  ))}
                </span>
              )}
              <span className="inline-flex items-center gap-1 text-emerald-300">
                <span className="h-2 w-2 rounded-sm bg-emerald-500/70" />
                Full ({trendRegimeSummary.fullPct}%)
              </span>
              <span className="inline-flex items-center gap-1 text-yellow-300">
                <span className="h-2 w-2 rounded-sm bg-yellow-500/70" />
                Half ({trendRegimeSummary.halfPct}%)
              </span>
              <span className="inline-flex items-center gap-1 text-rose-300">
                <span className="h-2 w-2 rounded-sm bg-rose-500/70" />
                Zero ({trendRegimeSummary.cashPct}%)
              </span>
            </span>
          ) : isTrendStrategy && tradeSide === 'all' && classifiedOverlayPins.length > 0 ? (
            <span className="inline-flex items-center gap-2 rounded-full border border-slate-700/80 bg-slate-900/90 px-2.5 py-0.5 font-mono text-[10px] text-slate-300">
              <span className="text-slate-400">
                Trend pins ({tickerFilter ?? 'Portfolio'}):
              </span>
              <span className="inline-flex items-center gap-1 text-emerald-300">
                <span className="h-2 w-2 rounded-full bg-emerald-500" />
                Full ({trendPinCounts.full})
              </span>
              <span className="inline-flex items-center gap-1 text-yellow-300">
                <span className="h-2 w-2 rounded-full bg-yellow-500" />
                Half ({trendPinCounts.half})
              </span>
              <span className="inline-flex items-center gap-1 text-rose-300">
                <span className="h-2 w-2 rounded-full bg-rose-500" />
                Zero ({trendPinCounts.zero})
              </span>
            </span>
          ) : (
            strategyFilter !== undefined && (
              <span
                title="Select a Trend Following strategy to enable Trend shading"
                className="inline-flex flex-wrap items-center gap-2 rounded-full border border-slate-800/80 bg-slate-900/40 px-2.5 py-0.5 font-mono text-[10px] text-slate-500 opacity-50 select-none"
              >
                <span>Trend shading:</span>
                <span
                  role="group"
                  aria-label="Trend shading asset selector"
                  className="inline-flex items-center gap-0.5 rounded-md border border-slate-800/80 bg-slate-950/60 p-0.5"
                >
                  <button
                    type="button"
                    disabled
                    className="cursor-not-allowed rounded px-1.5 py-0.5 text-[10px] font-medium text-slate-500"
                  >
                    Portfolio
                  </button>
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Full
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Half
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Zero
                </span>
              </span>
            )
          )}

          {(hasActiveTradeFilter || selectedRebalanceEvents.length > 0) && (
            <div className="flex w-full flex-wrap items-center gap-2 border-t border-slate-800/70 pt-2">
              {hasActiveTradeFilter && (
                <span
                  className={`inline-flex items-center gap-1.5 rounded-full border py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium ${
                    tradeSide === 'buy'
                      ? 'border-emerald-500/40 bg-emerald-500/15 text-emerald-200'
                      : tradeSide === 'sell'
                        ? 'border-rose-500/40 bg-rose-500/15 text-rose-200'
                        : 'border-sky-500/40 bg-sky-500/15 text-sky-200'
                  }`}
                >
                  <span>
                    {tradeSide === 'buy' ? 'Buys' : tradeSide === 'sell' ? 'Sells' : 'Trades'}
                    {tickerFilter ? ` · ${tickerFilter}` : ' · Net cash'} (
                    {eventOverlayEvents.length})
                  </span>
                  {onClearTradeFilter && (
                    <button
                      type="button"
                      onClick={onClearTradeFilter}
                      aria-label="Clear trade filter"
                      title="Clear Buy/Sell and ticker filter"
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full opacity-80 transition hover:bg-white/15 hover:opacity-100"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              )}

              {selectedRebalanceEvents.map((ev) => (
                <span
                  key={ev.date}
                  className="inline-flex flex-wrap items-center gap-1.5 rounded-full border border-amber-500/45 bg-amber-500/15 py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium text-amber-200"
                >
                  <MapPin className="h-3 w-3 text-amber-400" aria-hidden="true" />
                  <span className="font-semibold text-amber-100">{ev.date}</span>
                  <span className="text-amber-300/70">·</span>
                  <span>{formatRebalanceTriggersSummary(ev.triggers)}</span>
                  <span className="text-amber-300/70">·</span>
                  <span className="tabular-nums text-amber-100">
                    {formatCurrency(ev.portfolio_value, 0)}
                  </span>
                  {onRemoveSelectedEvent && (
                    <button
                      type="button"
                      onClick={() => onRemoveSelectedEvent(ev.date)}
                      aria-label={`Clear pinned rebalance ${ev.date}`}
                      title={`Unpin rebalance on ${ev.date} from chart`}
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full text-amber-300 transition hover:bg-amber-500/30 hover:text-white"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              ))}

              {selectedRebalanceEvents.length >= 2 && onClearSelectedEvents && (
                <button
                  type="button"
                  onClick={onClearSelectedEvents}
                  aria-label="Clear all pinned rebalances"
                  className="rounded-full border border-slate-700/80 bg-slate-900 px-2.5 py-0.5 font-mono text-[11px] text-slate-300 transition hover:border-amber-500/40 hover:text-amber-200"
                >
                  Clear all ({selectedRebalanceEvents.length})
                </button>
              )}
            </div>
          )}
        </div>
      )}

      {/* Chart */}
      <div ref={chartContainerRef} className="mt-4 h-[350px] w-full">
        <ResponsiveContainer width="100%" height="100%">
          <LineChart
            data={chartData}
            syncId="equity-sync"
            margin={{ top: 10, right: 12, left: 4, bottom: 4 }}
          >
            <CartesianGrid stroke="#1e293b" strokeDasharray="3 3" vertical={false} />
            <XAxis
              dataKey="date"
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 11, fontFamily: 'JetBrains Mono' }}
              tickMargin={8}
              minTickGap={48}
              tickFormatter={(v: string) => v.slice(0, 7)}
            />
            <YAxis
              scale={scale === 'log' ? 'log' : 'auto'}
              domain={['auto', 'auto']}
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 11, fontFamily: 'JetBrains Mono' }}
              width={68}
              tickFormatter={(v: number) =>
                v >= 1000 ? `$${(v / 1000).toFixed(v >= 100_000 ? 0 : 1)}k` : `$${v.toFixed(0)}`
              }
            />
            <Tooltip
              content={({ active, payload, label }) => (
                <EquityTooltip
                  active={active}
                  payload={payload as readonly TooltipPayloadEntry[] | undefined}
                  label={label}
                  initialCapital={data.initial_capital}
                  rebalanceEventByDate={rebalanceEventByDate}
                />
              )}
            />

            {trendRegimeSummary.bands.map((band) => (
              <ReferenceArea
                key={`trend-band-${band.startDate}-${band.regime}`}
                x1={band.startDate}
                x2={band.endDate}
                fill={TREND_REGIME_HEX[band.regime]}
                fillOpacity={0.15}
                strokeOpacity={0}
                ifOverflow="hidden"
              />
            ))}

            {rebalanceDates.map((d) => (
              <ReferenceLine
                key={`tick-${d}`}
                x={d}
                stroke="#10b981"
                strokeOpacity={0.28}
                strokeDasharray="2 3"
              />
            ))}

            {classifiedOverlayPins.map((pin) => {
              if (selectedRebalanceDateSet.has(pin.event.date)) return null;
              return (
                <ReferenceLine
                  key={`overlay-line-${pin.event.date}`}
                  x={pin.event.date}
                  stroke={EVENT_PIN_HEX[pin.tone]}
                  strokeOpacity={0.78}
                  strokeWidth={1.75}
                  strokeDasharray="4 3"
                />
              );
            })}

            {selectedRebalanceEvents.map((ev) => (
              <ReferenceLine
                key={`pinned-line-${ev.date}`}
                x={ev.date}
                stroke="#f59e0b"
                strokeOpacity={0.95}
                strokeWidth={2.2}
                strokeDasharray="4 3"
              />
            ))}

            {showDcaDollars && (
              <Line
                type="monotone"
                dataKey="__net_invested"
                name="Net Invested"
                stroke="#64748b"
                strokeWidth={1.4}
                strokeDasharray="4 4"
                dot={false}
                isAnimationActive={false}
              />
            )}

            {seriesMeta.map((s) =>
              hidden[s.key] ? null : (
                <Line
                  key={s.key}
                  type="monotone"
                  dataKey={s.key}
                  name={s.label}
                  stroke={s.color}
                  strokeWidth={s.key === activePortfolioKey || s.isCustomBacktest ? 2.5 : 1.6}
                  strokeOpacity={s.key === activePortfolioKey || s.isCustomBacktest ? 1 : 0.85}
                  dot={false}
                  activeDot={{ r: 4, strokeWidth: 0 }}
                  isAnimationActive={false}
                />
              )
            )}

            {classifiedOverlayPins.length <= 150 &&
              classifiedOverlayPins.map((pin) => {
                if (selectedRebalanceDateSet.has(pin.event.date)) return null;
                const yVal = getActiveYValue(pin.event.date);
                if (yVal === null) return null;
                return (
                  <ReferenceDot
                    key={`overlay-dot-${pin.event.date}`}
                    x={pin.event.date}
                    y={yVal}
                    r={4.5}
                    fill={EVENT_PIN_HEX[pin.tone]}
                    stroke="#060a12"
                    strokeWidth={1.75}
                    isFront
                  />
                );
              })}

            {selectedRebalanceEvents.map((ev) => {
              const yVal = getActiveYValue(ev.date);
              if (yVal === null) return null;
              return (
                <ReferenceDot
                  key={`pinned-dot-${ev.date}`}
                  x={ev.date}
                  y={yVal}
                  r={5.5}
                  fill="#f59e0b"
                  stroke="#060a12"
                  strokeWidth={2}
                  isFront
                />
              );
            })}
          </LineChart>
        </ResponsiveContainer>
      </div>

      {children}

      {screenshotNotice && (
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
            onClick={dismissScreenshotNotice}
            aria-label="Dismiss notification"
            className="rounded p-0.5 text-slate-500 transition hover:bg-slate-800 hover:text-slate-200"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
    </div>
  );
}
