import type {
  BacktestPoint,
  BacktestResponse,
  BenchmarksResponse,
  ChartPoint,
  CommonBacktestView,
  PerformanceMetrics,
  SeriesEntry,
  StrategyTelemetryPoint,
} from '../../types';
import { DEFAULT_RISK_FREE_RATE_PCT, ISO_DATE_PATTERN } from '../../utils';
import {
  backtestKey,
  type Backtest,
  type BacktestSnapshot,
  type MergeViewOptions,
} from '../domain/backtest';
import {
  BENCHMARK_SERIES_COLORS,
  savedPortfolioColor as pickPortfolioSeriesColor,
} from '../seriesColors';
import { formatTickerDisplay, normalizeTickerSymbol } from '../tickerSymbol';
import {
  calendarDaysBetween,
  calendarYearsBetween,
  computeMetricsFromValues,
  computeMoneyWeightedMetricsFromDcaPoints,
} from './quantMetrics';

/**
 * Pure mapper converting a `BacktestResponse` into a `BacktestSnapshot` with zero side effects.
 * Callers that want to persist discovered on-chain display labels should invoke
 * `rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage)` at the fetch effect boundary.
 */
export function snapshotFromResponse(
  resp: BacktestResponse,
  displayName: string
): BacktestSnapshot {
  const allocSummary =
    displayName && displayName !== resp.portfolio.label ? `${resp.portfolio.label} · ` : '';
  const strategySuffix =
    resp.portfolio.strategies && resp.portfolio.strategies.length > 0
      ? resp.portfolio.strategies.join(' + ')
      : '';
  const subtitle =
    strategySuffix && resp.portfolio.rebalance_count > 0
      ? `${allocSummary}${strategySuffix} (${resp.portfolio.rebalance_count}x)`
      : strategySuffix
        ? `${allocSummary}${strategySuffix}`
        : `${allocSummary}Buy & Hold`;

  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    subtitle,
    expense_ratio_pct: resp.portfolio.expense_ratio_pct,
    risk_free_rate: resp.risk_free_rate,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    limiting_ticker: resp.limiting_ticker,
    ticker_coverage: resp.ticker_coverage,
    metrics: resp.portfolio.metrics,
    allocations: resp.portfolio.allocations,
    rebalance_count: resp.portfolio.rebalance_count,
    rebalance_events: resp.portfolio.rebalance_events,
    realized_gains: resp.portfolio.realized_gains,
    ...(resp.portfolio.tax_drag_summary
      ? { tax_drag_summary: resp.portfolio.tax_drag_summary }
      : {}),
    strategies: resp.portfolio.strategies,
    ...(resp.portfolio.strategy_metadata && resp.portfolio.strategy_metadata.length > 0
      ? { strategy_metadata: resp.portfolio.strategy_metadata }
      : {}),
    strategy_telemetry: resp.portfolio.strategy_telemetry,
    dca_summary: resp.dca_summary,
    points: resp.series.filter((pt) => Number.isFinite(pt.value) && Number.isFinite(pt.dd)),
  };
}

const KNOWN_BENCHMARK_META: Readonly<Record<string, { label: string; description: string }>> = {
  VT: {
    label: 'Global Stock Market',
    description: 'Vanguard Total World Stock ETF (VT)',
  },
  AOR: {
    label: 'AOR (60/40)',
    description: 'iShares Core Growth Allocation ETF (AOR)',
  },
  SPY: {
    label: 'S&P 500',
    description: 'SPDR S&P 500 ETF Trust (SPY)',
  },
  QQQ: {
    label: 'Nasdaq',
    description: 'Invesco QQQ Trust (QQQ)',
  },
};

/**
 * Pure mapper converting a single-ticker buy-and-hold `BacktestResponse` into a single-entry
 * `BenchmarksResponse` so any user-chosen benchmark ticker flows through the same merge pipeline.
 */
export function buildBenchmarksResponseFromSingleBacktest(
  ticker: string,
  resp: BacktestResponse
): BenchmarksResponse {
  const cleanTicker = normalizeTickerSymbol(ticker);
  const coverageName = resp.ticker_coverage.find((c) => c.ticker === cleanTicker)?.name;
  const known = KNOWN_BENCHMARK_META[cleanTicker];
  const label = known ? known.label : formatTickerDisplay(cleanTicker, coverageName);
  const description =
    known?.description ?? coverageName ?? `${label} (100% Buy & Hold Benchmark)`;

  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    initial_capital: resp.initial_capital,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    risk_free_rate: resp.risk_free_rate,
    benchmarks: [
      {
        ticker: cleanTicker,
        label,
        description,
        start_date: resp.start_date,
        end_date: resp.end_date,
        same_window: true,
        expense_ratio_pct: resp.portfolio.expense_ratio_pct,
        metrics: resp.portfolio.metrics,
      },
    ],
    series: resp.series
      .filter((pt) => Number.isFinite(pt.value) && Number.isFinite(pt.dd))
      .map((pt) => ({
        date: pt.date,
        benchmarks: { [cleanTicker]: pt.value },
        benchmark_dds: { [cleanTicker]: pt.dd },
        ...(typeof pt.rf_pct === 'number' ? { rf_pct: pt.rf_pct } : {}),
        ...(typeof pt.div_yield === 'number' && pt.div_yield > 0
          ? { benchmark_divs: { [cleanTicker]: pt.div_yield } }
          : {}),
      })),
  };
}

/**
 * Combines one or more single-ticker `BenchmarksResponse` objects into a unified `BenchmarksResponse`,
 * deduplicating benchmark entries by ticker and unioning all trading dates chronologically.
 */
export function combineBenchmarksResponses(
  responses: readonly BenchmarksResponse[]
): BenchmarksResponse | null {
  if (responses.length === 0) return null;
  if (responses.length === 1) return responses[0];

  const seenTickers = new Set<string>();
  const mergedBenchmarks: BenchmarksResponse['benchmarks'] = [];
  const pointsByDate = new Map<
    string,
    {
      date: string;
      benchmarks: Record<string, number>;
      benchmark_dds: Record<string, number>;
      benchmark_divs?: Record<string, number>;
      rf_pct?: number;
    }
  >();

  let minStart = '';
  let maxEnd = '';

  for (const resp of responses) {
    const newTickers: string[] = [];
    for (const bench of resp.benchmarks) {
      const normalized = normalizeTickerSymbol(bench.ticker);
      if (seenTickers.has(normalized)) continue;
      seenTickers.add(normalized);
      newTickers.push(normalized);
      mergedBenchmarks.push({ ...bench, ticker: normalized });
    }
    if (newTickers.length === 0) continue;

    if (!minStart || (resp.start_date && resp.start_date < minStart)) {
      minStart = resp.start_date;
    }
    if (!maxEnd || (resp.end_date && resp.end_date > maxEnd)) {
      maxEnd = resp.end_date;
    }

    for (const pt of resp.series) {
      let existing = pointsByDate.get(pt.date);
      if (!existing) {
        existing = {
          date: pt.date,
          benchmarks: {},
          benchmark_dds: {},
          ...(typeof pt.rf_pct === 'number' ? { rf_pct: pt.rf_pct } : {}),
        };
        pointsByDate.set(pt.date, existing);
      } else if (existing.rf_pct === undefined && typeof pt.rf_pct === 'number') {
        existing.rf_pct = pt.rf_pct;
      }

      for (const ticker of newTickers) {
        const val = pt.benchmarks?.[ticker];
        if (typeof val === 'number' && Number.isFinite(val)) {
          existing.benchmarks[ticker] = val;
        }
        const dd = pt.benchmark_dds?.[ticker];
        if (typeof dd === 'number' && Number.isFinite(dd)) {
          existing.benchmark_dds[ticker] = dd;
        }
        const div = pt.benchmark_divs?.[ticker];
        if (typeof div === 'number' && div > 0) {
          existing.benchmark_divs ??= {};
          existing.benchmark_divs[ticker] = div;
        }
      }
    }
  }

  if (mergedBenchmarks.length === 0) return null;

  const sortedSeries = Array.from(pointsByDate.values()).sort((a, b) =>
    a.date < b.date ? -1 : a.date > b.date ? 1 : 0
  );
  const first = responses[0];
  return {
    start_date: sortedSeries[0]?.date ?? minStart,
    end_date: sortedSeries[sortedSeries.length - 1]?.date ?? maxEnd,
    initial_capital: first.initial_capital,
    risk_free_rate_pct: first.risk_free_rate_pct,
    risk_free_rate: first.risk_free_rate,
    benchmarks: mergedBenchmarks,
    series: sortedSeries,
  };
}

export function buildEmptyBaseView(
  initialCapital = 10000,
  riskFreeRatePct = DEFAULT_RISK_FREE_RATE_PCT
): CommonBacktestView {
  return {
    start_date: '',
    end_date: '',
    years: 0,
    initial_capital: initialCapital,
    risk_free_rate_pct: riskFreeRatePct,
    entries: [],
    series: [],
  };
}

export function buildBaseViewFromBenchmarks(resp: BenchmarksResponse): CommonBacktestView {
  return {
    start_date: resp.start_date,
    end_date: resp.end_date,
    years: calendarYearsBetween(resp.start_date, resp.end_date),
    initial_capital: resp.initial_capital,
    risk_free_rate_pct: resp.risk_free_rate_pct,
    entries: resp.benchmarks.map((b) => ({ kind: 'benchmark', ...b })),
    series: resp.series.map((pt) => {
      const benchmarks: Record<string, number> = {};
      for (const [k, v] of Object.entries(pt.benchmarks ?? {})) {
        if (typeof v === 'number') benchmarks[k] = v;
      }
      const benchmark_dds: Record<string, number> = {};
      for (const [k, v] of Object.entries(pt.benchmark_dds ?? {})) {
        if (typeof v === 'number') benchmark_dds[k] = v;
      }
      const benchmarks_dca: Record<string, number> | undefined = pt.benchmarks_dca
        ? Object.fromEntries(
            Object.entries(pt.benchmarks_dca).filter(
              (entry): entry is [string, number] => typeof entry[1] === 'number'
            )
          )
        : undefined;
      const benchmark_divs: Record<string, number> | undefined = pt.benchmark_divs
        ? Object.fromEntries(
            Object.entries(pt.benchmark_divs).filter(
              (entry): entry is [string, number] => typeof entry[1] === 'number'
            )
          )
        : undefined;
      return {
        date: pt.date,
        benchmarks,
        benchmark_dds,
        rebalanced: false,
        ...(benchmarks_dca ? { benchmarks_dca } : {}),
        ...(pt.rf_pct !== undefined ? { rf_pct: pt.rf_pct } : {}),
        ...(benchmark_divs ? { benchmark_divs } : {}),
      };
    }),
  };
}

const MAX_TRAILING_CLOSED_MARKET_DAYS = 4;

/**
 * Forward-fills closed-market gaps (weekends & market holidays) for display-only chart points so
 * Mon–Fri ETF curves render smoothly alongside 7-day/week crypto curves without blinking out of
 * hover tooltips. Called strictly AFTER all performance metrics are computed on real trading days.
 */
function carryForwardClosedDays(
  series: readonly ChartPoint[],
  entries: readonly SeriesEntry[]
): ChartPoint[] {
  if (series.length === 0 || entries.length === 0) return [...series];

  const lastVal = new Map<string, number>();
  const lastDd = new Map<string, number>();
  const lastDca = new Map<string, number>();
  let lastNetInvested: number | undefined;

  return series.map((pt) => {
    for (const [key, val] of Object.entries(pt.benchmarks)) {
      if (typeof val === 'number' && Number.isFinite(val)) {
        lastVal.set(key, val);
      }
    }
    for (const [key, dd] of Object.entries(pt.benchmark_dds)) {
      if (typeof dd === 'number' && Number.isFinite(dd)) {
        lastDd.set(key, dd);
      }
    }
    if (pt.benchmarks_dca) {
      for (const [key, val] of Object.entries(pt.benchmarks_dca)) {
        if (typeof val === 'number' && Number.isFinite(val)) {
          lastDca.set(key, val);
        }
      }
    }
    if (typeof pt.net_invested === 'number' && Number.isFinite(pt.net_invested)) {
      lastNetInvested = pt.net_invested;
    }

    let nextBenchmarks: Record<string, number> | null = null;
    let nextBenchmarkDds: Record<string, number> | null = null;
    let nextBenchmarksDca: Record<string, number> | null = null;
    let anyActiveDca = false;

    for (const entry of entries) {
      const withinActiveRange =
        pt.date >= entry.start_date &&
        (pt.date <= entry.end_date ||
          calendarDaysBetween(entry.end_date, pt.date) <= MAX_TRAILING_CLOSED_MARKET_DAYS);
      if (!withinActiveRange) continue;

      const key = entry.ticker;
      if (pt.benchmarks[key] === undefined) {
        const carriedVal = lastVal.get(key);
        if (carriedVal !== undefined) {
          if (nextBenchmarks === null) nextBenchmarks = { ...pt.benchmarks };
          nextBenchmarks[key] = carriedVal;
        }
      }
      if (pt.benchmark_dds[key] === undefined) {
        const carriedDd = lastDd.get(key);
        if (carriedDd !== undefined) {
          if (nextBenchmarkDds === null) nextBenchmarkDds = { ...pt.benchmark_dds };
          nextBenchmarkDds[key] = carriedDd;
        }
      }
      if (lastDca.has(key)) {
        anyActiveDca = true;
        if (pt.benchmarks_dca?.[key] === undefined) {
          const carriedDca = lastDca.get(key);
          if (carriedDca !== undefined) {
            if (nextBenchmarksDca === null) {
              nextBenchmarksDca = pt.benchmarks_dca ? { ...pt.benchmarks_dca } : {};
            }
            nextBenchmarksDca[key] = carriedDca;
          }
        }
      }
    }

    const carriedNetInvested =
      pt.net_invested === undefined && anyActiveDca ? lastNetInvested : undefined;

    if (
      nextBenchmarks === null &&
      nextBenchmarkDds === null &&
      nextBenchmarksDca === null &&
      carriedNetInvested === undefined
    ) {
      return pt;
    }

    return {
      ...pt,
      ...(nextBenchmarks !== null ? { benchmarks: nextBenchmarks } : {}),
      ...(nextBenchmarkDds !== null ? { benchmark_dds: nextBenchmarkDds } : {}),
      ...(nextBenchmarksDca !== null ? { benchmarks_dca: nextBenchmarksDca } : {}),
      ...(carriedNetInvested !== undefined ? { net_invested: carriedNetInvested } : {}),
    };
  });
}

/**
 * Merges `Backtest` snapshots directly into the chart/table `CommonBacktestView`, rebasing
 * benchmarks and custom backtests onto the active common or date-filtered window.
 */
export function mergeBacktestsIntoView(
  baseView: CommonBacktestView,
  backtests: readonly Backtest[],
  snapshots: Record<string, BacktestSnapshot>,
  options: MergeViewOptions = {}
): CommonBacktestView {
  const usedColors = new Set<string>(
    Object.values(BENCHMARK_SERIES_COLORS).map((hex) => hex.toLowerCase())
  );
  const hydrated: Array<{
    key: string;
    bt: Backtest;
    snap: BacktestSnapshot;
    color: string;
  }> = [];

  for (const bt of backtests) {
    const key = backtestKey(bt);
    const snap = snapshots[key];
    if (!snap) continue;
    const color = pickPortfolioSeriesColor(hydrated.length, usedColors);
    usedColors.add(color.toLowerCase());
    hydrated.push({ key, bt, snap, color });
  }

  const hidden = options.hidden ?? {};
  const alignToCommonWindow = options.alignToCommonWindow ?? false;
  const useMoneyWeighted = options.dcaMode === 'dollar';
  const reqStart =
    options.dateRange?.startDate && ISO_DATE_PATTERN.test(options.dateRange.startDate)
      ? options.dateRange.startDate
      : null;
  const reqEnd =
    options.dateRange?.endDate && ISO_DATE_PATTERN.test(options.dateRange.endDate)
      ? options.dateRange.endDate
      : null;

  const backtestPointMaps = new Map<string, Map<string, BacktestPoint>>();
  for (const { key, snap } of hydrated) {
    const byDate = new Map<string, BacktestPoint>();
    for (const pt of snap.points) {
      byDate.set(pt.date, pt);
    }
    backtestPointMaps.set(key, byDate);
  }

  let masterSeries = baseView.series;
  if (hydrated.length > 0) {
    const existingDates = new Set(baseView.series.map((pt) => pt.date));
    const extraByDate = new Map<string, number | undefined>();
    for (const { snap } of hydrated) {
      for (const pt of snap.points) {
        if (!existingDates.has(pt.date) && !extraByDate.has(pt.date)) {
          extraByDate.set(pt.date, pt.rf_pct);
        }
      }
    }
    if (extraByDate.size > 0) {
      const extras = Array.from(extraByDate.entries()).map(([date, rfPct]) => ({
        date,
        benchmarks: {},
        benchmark_dds: {},
        rebalanced: false,
        ...(typeof rfPct === 'number' ? { rf_pct: rfPct } : {}),
      }));
      masterSeries = [...baseView.series, ...extras].sort((a, b) =>
        a.date < b.date ? -1 : a.date > b.date ? 1 : 0
      );
    }
  }

  const visibleBounds: Array<{ start: string; end: string }> = [];
  for (const entry of baseView.entries) {
    if (!hidden[entry.ticker]) {
      visibleBounds.push({ start: entry.start_date, end: entry.end_date });
    }
  }
  for (const { key, snap } of hydrated) {
    if (!hidden[key]) {
      visibleBounds.push({ start: snap.start_date, end: snap.end_date });
    }
  }

  const masterStart = masterSeries[0]?.date ?? baseView.start_date;
  const masterEnd = masterSeries[masterSeries.length - 1]?.date ?? baseView.end_date;

  let baseEffectiveStart = masterStart;
  let baseEffectiveEnd = masterEnd;

  if (visibleBounds.length > 0) {
    if (alignToCommonWindow) {
      let latestStart = visibleBounds[0].start;
      let earliestEnd = visibleBounds[0].end;
      for (let i = 1; i < visibleBounds.length; i++) {
        if (visibleBounds[i].start > latestStart) latestStart = visibleBounds[i].start;
        if (visibleBounds[i].end < earliestEnd) earliestEnd = visibleBounds[i].end;
      }
      if (latestStart <= earliestEnd) {
        baseEffectiveStart = latestStart;
        baseEffectiveEnd = earliestEnd;
      }
    } else {
      let earliestStart = visibleBounds[0].start;
      let latestEnd = visibleBounds[0].end;
      for (let i = 1; i < visibleBounds.length; i++) {
        if (visibleBounds[i].start < earliestStart) earliestStart = visibleBounds[i].start;
        if (visibleBounds[i].end > latestEnd) latestEnd = visibleBounds[i].end;
      }
      baseEffectiveStart = earliestStart;
      baseEffectiveEnd = latestEnd;
    }
  }

  let effectiveStart = baseEffectiveStart;
  let effectiveEnd = baseEffectiveEnd;
  if (reqStart && reqStart > effectiveStart) {
    effectiveStart = reqStart;
  }
  if (reqEnd && reqEnd < effectiveEnd) {
    effectiveEnd = reqEnd;
  }

  const filterSeries = (start: string, end: string) =>
    masterSeries.filter((pt) => pt.date >= start && pt.date <= end);

  let activeSeries = filterSeries(effectiveStart, effectiveEnd);
  if (activeSeries.length < 2) {
    activeSeries = filterSeries(baseEffectiveStart, baseEffectiveEnd);
  }
  if (activeSeries.length < 2) {
    activeSeries = masterSeries;
  }

  const activeStart = activeSeries[0]?.date ?? baseView.start_date;
  const activeEnd = activeSeries[activeSeries.length - 1]?.date ?? baseView.end_date;
  const windowChanged =
    activeStart !== baseView.start_date || activeEnd !== baseView.end_date;

  const builtInScales = new Map<string, number>();
  const rebasedBuiltInMetrics = new Map<
    string,
    { metrics: PerformanceMetrics; ddByDate: Map<string, number>; start: string; end: string }
  >();
  for (const bench of baseView.entries) {
    const dates: string[] = [];
    const rawValues: number[] = [];
    const rfPcts: Array<number | undefined> = [];
    const divYields: Array<number | undefined> = [];
    for (const pt of activeSeries) {
      const raw = pt.benchmarks?.[bench.ticker];
      if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) {
        dates.push(pt.date);
        rawValues.push(raw);
        rfPcts.push(pt.rf_pct);
        divYields.push(pt.benchmark_divs?.[bench.ticker]);
      }
    }
    const benchNeedsRebase =
      dates.length >= 2 &&
      (dates[0] !== bench.start_date || dates[dates.length - 1] !== bench.end_date);
    const scale = benchNeedsRebase && rawValues[0] > 0 ? baseView.initial_capital / rawValues[0] : 1;
    builtInScales.set(bench.ticker, scale);

    if (benchNeedsRebase) {
      const values = rawValues.map((v) => v * scale);
      const computed = computeMetricsFromValues(
        dates,
        values,
        baseView.risk_free_rate_pct,
        rfPcts,
        divYields
      );
      if (computed) {
        const ddByDate = new Map<string, number>();
        for (let i = 0; i < dates.length; i++) {
          ddByDate.set(dates[i], computed.drawdowns[i]);
        }
        rebasedBuiltInMetrics.set(bench.ticker, {
          metrics: computed.metrics,
          ddByDate,
          start: dates[0],
          end: dates[dates.length - 1],
        });
      }
    }
  }

  const backtestScales = new Map<string, number>();
  for (const { key } of hydrated) {
    const byDate = backtestPointMaps.get(key);
    let firstVal: number | null = null;
    if (byDate) {
      for (const pt of activeSeries) {
        const hit = byDate.get(pt.date);
        if (hit && hit.value > 0) {
          firstVal = hit.value;
          break;
        }
      }
    }
    backtestScales.set(key, firstVal ? baseView.initial_capital / firstVal : 1);
  }

  const rebasedBacktestMetrics = new Map<
    string,
    { metrics: PerformanceMetrics; ddByDate: Map<string, number>; start: string; end: string }
  >();
  for (const { key, snap } of hydrated) {
    const byDate = backtestPointMaps.get(key);
    if (!byDate) continue;
    const scale = backtestScales.get(key) ?? 1;
    const dates: string[] = [];
    const values: number[] = [];
    const dcaValues: number[] = [];
    const netInvestedValues: Array<number | undefined> = [];
    const rfPcts: Array<number | undefined> = [];
    const divYields: Array<number | undefined> = [];
    let allHaveDca = true;
    for (const pt of activeSeries) {
      const hit = byDate.get(pt.date);
      if (hit && hit.value > 0) {
        dates.push(pt.date);
        values.push(hit.value * scale);
        rfPcts.push(hit.rf_pct ?? pt.rf_pct);
        divYields.push(hit.div_yield);
        if (typeof hit.dca_value === 'number' && Number.isFinite(hit.dca_value)) {
          dcaValues.push(hit.dca_value);
          netInvestedValues.push(hit.net_invested);
        } else {
          allHaveDca = false;
        }
      }
    }
    const needsRecompute =
      dates.length >= 2 &&
      (dates[0] !== snap.start_date || dates[dates.length - 1] !== snap.end_date);
    if (needsRecompute) {
      const computed =
        useMoneyWeighted && allHaveDca && dcaValues.length === dates.length
          ? computeMoneyWeightedMetricsFromDcaPoints(
              dates,
              values,
              dcaValues,
              netInvestedValues,
              snap.risk_free_rate_pct,
              rfPcts,
              divYields
            )
          : computeMetricsFromValues(dates, values, snap.risk_free_rate_pct, rfPcts, divYields);
      if (computed) {
        const ddByDate = new Map<string, number>();
        for (let i = 0; i < dates.length; i++) {
          ddByDate.set(dates[i], computed.drawdowns[i]);
        }
        rebasedBacktestMetrics.set(key, {
          metrics: computed.metrics,
          ddByDate,
          start: dates[0],
          end: dates[dates.length - 1],
        });
      }
    }
  }

  const mergedSeries = activeSeries.map((chartPt) => {
    const nextBenchmarks: Record<string, number> = {};
    const nextBenchmarkDds: Record<string, number> = {};
    const nextBenchmarksDca: Record<string, number> = chartPt.benchmarks_dca
      ? { ...chartPt.benchmarks_dca }
      : {};
    let nextNetInvested = chartPt.net_invested;

    for (const [key, rawVal] of Object.entries(chartPt.benchmarks ?? {})) {
      const scale = builtInScales.get(key) ?? 1;
      nextBenchmarks[key] = rawVal * scale;
      const rebasedDd = rebasedBuiltInMetrics.get(key)?.ddByDate.get(chartPt.date);
      nextBenchmarkDds[key] = rebasedDd ?? chartPt.benchmark_dds?.[key] ?? 0;
    }

    for (const { key } of hydrated) {
      const hit = backtestPointMaps.get(key)?.get(chartPt.date);
      if (!hit) continue;
      const scale = backtestScales.get(key) ?? 1;
      nextBenchmarks[key] = hit.value * scale;
      const rebasedDd = rebasedBacktestMetrics.get(key)?.ddByDate.get(chartPt.date);
      const dcaDd = useMoneyWeighted && !rebasedDd ? hit.dca_dd : undefined;
      nextBenchmarkDds[key] = typeof dcaDd === 'number' ? dcaDd : (rebasedDd ?? hit.dd);
      if (typeof hit.dca_value === 'number') {
        nextBenchmarksDca[key] = hit.dca_value;
      }
      if (
        nextNetInvested === undefined &&
        !hidden[key] &&
        typeof hit.net_invested === 'number'
      ) {
        nextNetInvested = hit.net_invested;
      }
    }

    return {
      ...chartPt,
      benchmarks: nextBenchmarks,
      benchmark_dds: nextBenchmarkDds,
      ...(Object.keys(nextBenchmarksDca).length > 0 ? { benchmarks_dca: nextBenchmarksDca } : {}),
      ...(nextNetInvested !== undefined ? { net_invested: nextNetInvested } : {}),
    };
  });

  const customBacktests: SeriesEntry[] = hydrated.map(({ key, bt, snap, color }) => {
    const rebased = rebasedBacktestMetrics.get(key);
    const bStart = rebased?.start ?? snap.start_date;
    const bEnd = rebased?.end ?? snap.end_date;
    const moneyWeighted =
      useMoneyWeighted && !rebased ? snap.dca_summary?.money_weighted_metrics : undefined;
    const filteredEvents = rebased
      ? snap.rebalance_events.filter((e) => e.date >= bStart && e.date <= bEnd)
      : snap.rebalance_events;
    const filteredRealizedGains = snap.realized_gains
      ? rebased
        ? snap.realized_gains.filter((g) => g.date >= bStart && g.date <= bEnd)
        : snap.realized_gains
      : undefined;
    const filteredTelemetry = (() => {
      const raw = snap.strategy_telemetry;
      if (!raw || raw.length === 0) return undefined;
      if (!rebased) return raw;
      const inRange = raw.filter((pt) => pt.date >= bStart && pt.date <= bEnd);
      if (inRange.length === 0 || inRange[0].date > bStart) {
        let anchor: StrategyTelemetryPoint | undefined;
        for (const pt of raw) {
          if (pt.date <= bStart) anchor = pt;
          else break;
        }
        if (anchor) {
          return [{ ...anchor, date: bStart }, ...inRange];
        }
      }
      return inRange;
    })();
    return {
      kind: 'backtest',
      ticker: key,
      label: options.resolveBacktestLabel ? options.resolveBacktestLabel(bt) : bt.portfolio.name,
      description: snap.subtitle,
      start_date: bStart,
      end_date: bEnd,
      same_window: bStart === activeStart && bEnd === activeEnd,
      expense_ratio_pct: snap.expense_ratio_pct,
      metrics: moneyWeighted ?? rebased?.metrics ?? snap.metrics,
      allocations: snap.allocations,
      rebalance_count: rebased ? filteredEvents.length : snap.rebalance_count,
      rebalance_events: filteredEvents,
      ...(filteredRealizedGains && filteredRealizedGains.length > 0
        ? { realized_gains: filteredRealizedGains }
        : {}),
      ...(snap.tax_drag_summary ? { tax_drag_summary: snap.tax_drag_summary } : {}),
      ...(snap.strategies && snap.strategies.length > 0 ? { strategies: snap.strategies } : {}),
      ...(snap.strategy_metadata && snap.strategy_metadata.length > 0
        ? { strategy_metadata: snap.strategy_metadata }
        : {}),
      ...(filteredTelemetry && filteredTelemetry.length > 0
        ? { strategy_telemetry: filteredTelemetry }
        : {}),
      color,
    };
  });

  const updatedBuiltIns: SeriesEntry[] = baseView.entries.map((entry) => {
    const rebased = rebasedBuiltInMetrics.get(entry.ticker);
    if (!rebased) {
      return {
        ...entry,
        same_window: entry.start_date === activeStart && entry.end_date === activeEnd,
      };
    }
    return {
      ...entry,
      start_date: rebased.start,
      end_date: rebased.end,
      same_window: rebased.start === activeStart && rebased.end === activeEnd,
      metrics: rebased.metrics,
    };
  });

  const allEntries: SeriesEntry[] = [...customBacktests, ...updatedBuiltIns];
  const displaySeries = carryForwardClosedDays(mergedSeries, allEntries);

  return {
    ...baseView,
    start_date: activeStart,
    end_date: activeEnd,
    years:
      windowChanged || baseView.years <= 0
        ? calendarYearsBetween(activeStart, activeEnd)
        : baseView.years,
    entries: allEntries,
    series: displaySeries,
  };
}
