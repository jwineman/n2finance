import {
  createContext,
  use,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from 'react';
import type { ScreenshotResult } from '../../lib/chartScreenshot';
import type { ChartScale } from '../../lib/chartUrlState';
import {
  buildTrendRegimeBands,
  classifyEventPin,
  type EventPinClassification,
  type RebalanceChartMarkers,
  type RebalanceStrategyFilterOption,
  type TrendRegimeSummary,
} from '../../lib/rebalanceEvents';
import type { CommonBacktestView, DcaSummary, RebalanceEvent, StrategyTelemetryPoint } from '../../types';
import { downsampleSeries, formatCurrency, resolveEntryColors } from '../../utils';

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

export interface EquityPlotRow {
  date: string;
  rebalanced: boolean;
  [key: string]: string | number | boolean | undefined;
}

export interface SeriesMetaItem {
  readonly key: string;
  readonly label: string;
  readonly color: string;
  readonly isCustomBacktest: boolean;
}

export type ScreenshotStatus = 'idle' | 'copying' | ScreenshotResult | 'error';

export interface ScreenshotNotice {
  readonly kind: ScreenshotResult | 'error';
  readonly title: string;
  readonly detail: string;
}

export interface ClassifiedOverlayPin extends EventPinClassification {
  readonly event: RebalanceEvent;
}

export interface EquityChartProps {
  data: CommonBacktestView;
  hidden: Record<string, boolean>;
  onToggleSeries: (key: string) => void;
  scale: ChartScale;
  onChangeScale: (next: ChartScale) => void;
  showRebalances: boolean;
  onToggleRebalances: () => void;
  activePortfolioKey?: string;
  onRemoveBacktest?: (id: string) => void;
  dcaSummary?: DcaSummary;
  dcaMode?: DcaChartMode;
  onChangeDcaMode?: (mode: DcaChartMode) => void;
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

export interface EquityChartContextValue {
  readonly state: {
    readonly data: CommonBacktestView;
    readonly hidden: Record<string, boolean>;
    readonly scale: ChartScale;
    readonly showRebalances: boolean;
    readonly activePortfolioKey: string;
    readonly dcaSummary?: DcaSummary;
    readonly dcaMode: DcaChartMode;
    readonly hasDca: boolean;
    readonly showDcaDollars: boolean;
    readonly dateRange?: ChartDateRangeValue;
    readonly availableDateBounds?: { minDate: string; maxDate: string };
    readonly strategyFilter?: ChartStrategyFilter;
    readonly rebalanceMarkers?: RebalanceChartMarkers;
    readonly seriesMeta: readonly SeriesMetaItem[];
    readonly sourceRebalanceDates: readonly string[];
    readonly sourceRebalanceCount: number;
    readonly strategyVisualKind: RebalanceChartMarkers['strategyVisualKind'];
    readonly tradeSide: RebalanceChartMarkers['tradeSide'];
    readonly tickerFilter: string | null;
    readonly hasActiveTradeFilter: boolean;
    readonly isTrendStrategy: boolean;
    readonly showTrendShading: boolean;
    readonly telemetry: readonly StrategyTelemetryPoint[];
    readonly selectedRebalanceEvents: readonly RebalanceEvent[];
    readonly selectedRebalanceDateSet: ReadonlySet<string>;
    readonly eventOverlayEvents: readonly RebalanceEvent[];
    readonly rebalanceEventByDate: ReadonlyMap<string, RebalanceEvent>;
    readonly hasAnyActiveOverlay: boolean;
    readonly rebalanceDates: readonly string[];
    readonly classifiedOverlayPins: readonly ClassifiedOverlayPin[];
    readonly trendPinCounts: { readonly full: number; readonly half: number; readonly zero: number };
    readonly chartData: readonly EquityPlotRow[];
    readonly trendTickers: readonly string[];
    readonly trendRegimeSummary: TrendRegimeSummary;
    readonly screenshotStatus: ScreenshotStatus;
    readonly screenshotNotice: ScreenshotNotice | null;
  };
  readonly actions: {
    readonly onToggleSeries: (key: string) => void;
    readonly onChangeScale: (next: ChartScale) => void;
    readonly onToggleRebalances: () => void;
    readonly onRemoveBacktest?: (id: string) => void;
    readonly onChangeDcaMode?: (mode: DcaChartMode) => void;
    readonly onChangeDateRange?: (next: ChartDateRangeValue) => void;
    readonly onRemoveSelectedEvent?: (date: string) => void;
    readonly onClearSelectedEvents?: () => void;
    readonly onClearStrategyFilter?: () => void;
    readonly onClearTradeFilter?: () => void;
    readonly onChangeTickerFilter?: (ticker: string | null) => void;
    readonly handleCopyScreenshot: () => Promise<void>;
    readonly dismissScreenshotNotice: () => void;
    readonly getActiveYValue: (date: string) => number | null;
  };
  readonly meta: {
    readonly chartContainerRef: RefObject<HTMLDivElement | null>;
  };
}

const EquityChartContext = createContext<EquityChartContextValue | null>(null);

export function useEquityChart(): EquityChartContextValue {
  const ctx = use(EquityChartContext);
  if (!ctx) {
    throw new Error('EquityChart subcomponents must be rendered inside <EquityChart.Root>.');
  }
  return ctx;
}

export function EquityChartRoot({
  data,
  hidden,
  onToggleSeries,
  scale,
  onChangeScale,
  showRebalances,
  onToggleRebalances,
  activePortfolioKey = '',
  onRemoveBacktest,
  dcaSummary,
  dcaMode = 'dollar',
  onChangeDcaMode,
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

  const seriesMeta = useMemo<SeriesMetaItem[]>(() => {
    const entryColors = resolveEntryColors(data.entries);
    return data.entries.map((entry) => ({
      key: entry.ticker,
      label: entry.label,
      color: entryColors.get(entry.ticker) ?? '#94a3b8',
      isCustomBacktest: entry.kind === 'backtest',
    }));
  }, [data]);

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
      // Lazy-load the canvas/SVG screenshot exporter on demand so it stays out of initial paint.
      const { copyChartScreenshot } = await import('../../lib/chartScreenshot');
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

  const classifiedOverlayPins = useMemo<ClassifiedOverlayPin[]>(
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

  const chartData = useMemo<EquityPlotRow[]>(() => {
    const sampled = downsampleSeries(
      data.series,
      (p) => p.rebalanced || pinnedDates.has(p.date)
    );
    return sampled.map((p) => {
      const row: EquityPlotRow = {
        date: p.date,
        rebalanced: p.rebalanced || rebalanceEventByDate.has(p.date),
      };
      if (showDcaDollars && p.net_invested !== undefined) {
        row.__net_invested = p.net_invested;
      }
      for (const [k, v] of Object.entries(p.benchmarks)) {
        if (showDcaDollars && p.benchmarks_dca && p.benchmarks_dca[k] !== undefined) {
          row[k] = p.benchmarks_dca[k];
        } else {
          row[k] = v;
        }
      }
      return row;
    });
  }, [data.series, showDcaDollars, pinnedDates, rebalanceEventByDate]);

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

  const value: EquityChartContextValue = {
    state: {
      data,
      hidden,
      scale,
      showRebalances,
      activePortfolioKey,
      dcaSummary,
      dcaMode,
      hasDca,
      showDcaDollars,
      dateRange,
      availableDateBounds,
      strategyFilter,
      rebalanceMarkers,
      seriesMeta,
      sourceRebalanceDates,
      sourceRebalanceCount,
      strategyVisualKind,
      tradeSide,
      tickerFilter,
      hasActiveTradeFilter,
      isTrendStrategy,
      showTrendShading,
      telemetry,
      selectedRebalanceEvents,
      selectedRebalanceDateSet,
      eventOverlayEvents,
      rebalanceEventByDate,
      hasAnyActiveOverlay,
      rebalanceDates,
      classifiedOverlayPins,
      trendPinCounts,
      chartData,
      trendTickers,
      trendRegimeSummary,
      screenshotStatus,
      screenshotNotice,
    },
    actions: {
      onToggleSeries,
      onChangeScale,
      onToggleRebalances,
      onRemoveBacktest,
      onChangeDcaMode,
      onChangeDateRange,
      onRemoveSelectedEvent,
      onClearSelectedEvents,
      onClearStrategyFilter,
      onClearTradeFilter,
      onChangeTickerFilter,
      handleCopyScreenshot,
      dismissScreenshotNotice,
      getActiveYValue,
    },
    meta: {
      chartContainerRef,
    },
  };

  return (
    <EquityChartContext value={value}>
      <div className={className}>{children}</div>
    </EquityChartContext>
  );
}
