import {
  Activity,
  AlertCircle,
  BarChart3,
  Check,
  ChevronDown,
  Layers,
  Link2,
  Plus,
  TrendingUp,
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState, type ComponentPropsWithoutRef } from 'react';
import {
  BacktestWindowStrip,
  resolveChartStartLimiter,
  type VisibleSeriesStartBound,
} from './components/BacktestWindowStrip';
import { DrawdownChart } from './components/DrawdownChart';
import { EquityChart, type DcaChartMode } from './components/EquityChart';
import { MetricsTable } from './components/MetricsTable';
import { PortfolioBuilder, type TestRunConfig } from './components/PortfolioBuilder';
import {
  createDefaultPortfolioFormState,
  PortfoliosPage,
  type PortfolioFormState,
} from './components/PortfoliosPage';
import { RebalanceHistory } from './components/RebalanceHistory';
import { StrategyEditor } from './components/StrategyEditor';
import { StrategyKpiStrip, type StrategySummary } from './components/StrategyKpiStrip';
import { ExposureAllocationSection } from './components/StrategyTelemetryChart';
import {
  DEFAULT_TAX_INPUTS,
  parseTaxSettings,
  TaxEstimateCard,
  type TaxEstimateInputs,
} from './components/TaxEstimateCard';
import {
  DEFAULT_RISK_FREE_RATE_PCT,
  usePortfolioStore,
} from './hooks/usePortfolioStore';
import {
  type AppPage,
  type BacktestTab,
  buildChartSearchParams,
  type ChartScale,
  DEFAULT_BENCHMARK_TICKER,
  parseBacktestTabFromPathname,
  parsePageFromPathname,
  pathForBacktestTab,
  pathForPage,
} from './lib/chartUrlState';
import {
  backtestKey,
  buildBaseViewFromBenchmarks,
  buildEmptyBaseView,
  collectUniqueBenchmarkTickers,
  combineBenchmarksResponses,
  mergeBacktestsIntoView,
  resolveBacktestBenchmarkTicker,
  type Portfolio,
} from './lib/portfolioStore';
import {
  classifyStrategyVisualKind,
  EMPTY_REBALANCE_FILTER,
  extractRebalanceStrategyOptions,
  filterRebalanceEvents,
  type RebalanceChartMarkers,
  type RebalanceEventFilter,
} from './lib/rebalanceEvents';
import { formatBacktestLabel, portfolioKey, strategyKey } from './lib/strategyStore';
import type {
  BenchmarkResult,
  BenchmarksResponse,
  CommonBacktestView,
  PortfolioResult,
  RebalanceEvent,
  SeriesEntry,
  Strategy,
} from './types';
import { downsampleSeries, resolveEntryColors } from './utils';

export { DEFAULT_RISK_FREE_RATE_PCT };

interface AppLinkProps extends Omit<ComponentPropsWithoutRef<'a'>, 'onClick'> {
  onNavigate: () => void;
}

function AppLink({ onNavigate, ...props }: AppLinkProps) {
  return (
    <a
      {...props}
      onClick={(e) => {
        if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
          e.preventDefault();
          onNavigate();
        }
      }}
    />
  );
}

export default function App() {
  const {
    initialStore,
    benchmarkTicker,
    fallbackBenchmarkTickers,
    benchmarkCacheByTicker,
    portfolios,
    pickerPortfolios,
    backtests,
    strategies,
    snapshots,
    loading,
    loadingBacktest,
    error,
    runUserBacktest,
    saveBasePortfolio,
    deleteBasePortfolio,
    removeActiveBacktest,
    saveStrategy,
    deleteStrategy,
  } = usePortfolioStore();

  const [activePage, setActivePage] = useState<AppPage>(() =>
    parsePageFromPathname(window.location.pathname)
  );
  const [linkCopied, setLinkCopied] = useState(false);
  const [config, setConfig] = useState<TestRunConfig>(() => ({
    selectedPortfolioKey: initialStore.selectedPortfolioKey,
    strategies: [],
    benchmarkTicker: initialStore.urlState.benchmarkTicker ?? DEFAULT_BENCHMARK_TICKER,
    alignToBenchmarks: true,
    initialCapital: '10000',
    riskFreeRate: { kind: 'historical' },
  }));
  const [activeBacktestKey, setActiveBacktestKey] = useState<string | null>(null);
  const [hiddenSeries, setHiddenSeries] = useState<Record<string, boolean>>(initialStore.hidden);
  const [scale, setScale] = useState<ChartScale>(initialStore.urlState.scale);
  const [chartDateRange, setChartDateRange] = useState<{ startDate: string; endDate: string }>({
    startDate: initialStore.urlState.startDate ?? '',
    endDate: initialStore.urlState.endDate ?? '',
  });
  const [dcaChartMode, setDcaChartMode] = useState<DcaChartMode>('dollar');
  const [showRebalances, setShowRebalances] = useState<boolean>(
    initialStore.urlState.showRebalances
  );
  const [selectedStrategyKey, setSelectedStrategyKey] = useState<string | null>(
    initialStore.initialSelectedStrategyKey
  );
  const [backtestTab, setBacktestTab] = useState<BacktestTab>(() =>
    parseBacktestTabFromPathname(window.location.pathname)
  );
  const [taxInputs, setTaxInputs] = useState<TaxEstimateInputs>(DEFAULT_TAX_INPUTS);
  const [rebalanceFilterState, setRebalanceFilterState] = useState<
    | { kind: 'initial_url'; strategy: string }
    | { kind: 'scoped'; portfolioKey: string; filter: RebalanceEventFilter }
    | null
  >(() =>
    initialStore.urlState.strategyFilter
      ? { kind: 'initial_url', strategy: initialStore.urlState.strategyFilter }
      : null
  );
  const [pinnedRebalancesState, setPinnedRebalancesState] = useState<{
    portfolioKey: string;
    dates: readonly string[];
  } | null>(null);
  const [builderExpanded, setBuilderExpanded] = useState(false);
  const [portfolioFormState, setPortfolioFormState] = useState<PortfolioFormState>(() =>
    createDefaultPortfolioFormState()
  );

  const hiddenSeriesRef = useRef(hiddenSeries);
  hiddenSeriesRef.current = hiddenSeries;

  // Keep browser Back/Forward buttons in sync with URL pathname
  useEffect(() => {
    const onPopState = () => {
      setActivePage(parsePageFromPathname(window.location.pathname));
      setBacktestTab(parseBacktestTabFromPathname(window.location.pathname));
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  const enabledBacktests = useMemo(
    () => backtests.filter((bt) => !hiddenSeries[backtestKey(bt)]),
    [backtests, hiddenSeries]
  );

  // Deduplicated benchmarks across currently enabled backtests (falling back to URL/default
  // benchmarks when no backtests are enabled so benchmark-only views still work cleanly).
  const activeBenchmarkTickers = useMemo(
    () => collectUniqueBenchmarkTickers(enabledBacktests, fallbackBenchmarkTickers),
    [enabledBacktests, fallbackBenchmarkTickers]
  );

  const benchmarkData = useMemo(
    () =>
      combineBenchmarksResponses(
        activeBenchmarkTickers
          .map((ticker) => benchmarkCacheByTicker[ticker])
          .filter((resp): resp is BenchmarksResponse => resp !== undefined)
      ),
    [activeBenchmarkTickers, benchmarkCacheByTicker]
  );

  const allSeriesKeys = activeBenchmarkTickers;

  const navigateToPage = useCallback((page: AppPage, overridePath?: string) => {
    const targetPath = overridePath ?? pathForPage(page);
    if (window.location.pathname !== targetPath) {
      window.history.pushState(null, '', `${targetPath}${window.location.search}`);
    }
    setActivePage(page);
    if (page === 'backtest') {
      setBacktestTab(parseBacktestTabFromPathname(targetPath));
    }
  }, []);

  const navigateToBacktestTab = useCallback((tab: BacktestTab) => {
    const targetPath = pathForBacktestTab(tab);
    if (window.location.pathname !== targetPath) {
      window.history.pushState(null, '', `${targetPath}${window.location.search}`);
    }
    setActivePage('backtest');
    setBacktestTab(tab);
  }, []);

  const handleCopyShareLink = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(window.location.href);
      setLinkCopied(true);
      window.setTimeout(() => setLinkCopied(false), 2000);
    } catch {
      // Ignore clipboard failures in restricted contexts
    }
  }, []);

  const handleOpenCreateBacktest = useCallback(() => {
    setBuilderExpanded(true);
    if (activePage !== 'backtest') {
      navigateToPage('backtest');
    }
    window.requestAnimationFrame(() => {
      document
        .getElementById('custom-portfolio-builder')
        ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    });
  }, [activePage, navigateToPage]);

  const applyBacktestRekeys = useCallback((rekeyedBacktests: ReadonlyArray<[string, string]>) => {
    if (rekeyedBacktests.length === 0) return;
    const map = new Map(rekeyedBacktests);
    setHiddenSeries((prev) => {
      let changed = false;
      const next = { ...prev };
      for (const [oldKey, newKey] of rekeyedBacktests) {
        if (oldKey in prev) {
          next[newKey] = prev[oldKey];
          delete next[oldKey];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
    setActiveBacktestKey((prev) => (prev ? (map.get(prev) ?? prev) : prev));
    setSelectedStrategyKey((prev) => (prev ? (map.get(prev) ?? prev) : prev));
    setRebalanceFilterState((prev) => {
      if (prev?.kind !== 'scoped') return prev;
      const rekeyed = map.get(prev.portfolioKey);
      return rekeyed ? { ...prev, portfolioKey: rekeyed } : prev;
    });
  }, []);

  const handleRunBacktest = useCallback(async () => {
    const outcome = await runUserBacktest(config);
    if (!outcome) return;

    setConfig((prev) =>
      prev.selectedPortfolioKey === outcome.portfolioKey
        ? prev
        : { ...prev, selectedPortfolioKey: outcome.portfolioKey }
    );
    setActiveBacktestKey(outcome.backtestKey);
    setHiddenSeries((prev) => ({
      ...prev,
      [outcome.backtestKey]: false,
      [outcome.benchmarkTicker]: false,
    }));
    setSelectedStrategyKey(outcome.backtestKey);
    setRebalanceFilterState((prev) => (prev?.kind === 'initial_url' ? null : prev));
    if (backtestTab !== 'chart') {
      navigateToBacktestTab('chart');
    }

    document
      .getElementById('growth-chart-section')
      ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }, [config, runUserBacktest, backtestTab, navigateToBacktestTab]);

  const commonView: CommonBacktestView | null = useMemo(() => {
    const hasHydratedBacktest = backtests.some((bt) => Boolean(snapshots[backtestKey(bt)]));
    if (!benchmarkData && !hasHydratedBacktest) return null;
    const baseView = benchmarkData
      ? buildBaseViewFromBenchmarks(benchmarkData)
      : buildEmptyBaseView(10000, DEFAULT_RISK_FREE_RATE_PCT);
    return mergeBacktestsIntoView(baseView, backtests, snapshots, {
      hidden: hiddenSeries,
      alignToCommonWindow: config.alignToBenchmarks,
      dcaMode: dcaChartMode,
      dateRange: chartDateRange,
      resolveBacktestLabel: (bt) => formatBacktestLabel(bt),
    });
  }, [
    benchmarkData,
    config.alignToBenchmarks,
    backtests,
    snapshots,
    hiddenSeries,
    dcaChartMode,
    chartDateRange,
  ]);

  const availableDateBounds = useMemo(() => {
    let minDate = benchmarkData ? (benchmarkData.series[0]?.date ?? benchmarkData.start_date) : '';
    let maxDate = benchmarkData
      ? (benchmarkData.series[benchmarkData.series.length - 1]?.date ?? benchmarkData.end_date)
      : '';
    for (const bt of backtests) {
      const snap = snapshots[backtestKey(bt)];
      if (!snap) continue;
      if (!minDate || snap.start_date < minDate) minDate = snap.start_date;
      if (!maxDate || snap.end_date > maxDate) maxDate = snap.end_date;
    }
    if (!minDate || !maxDate) return undefined;
    return { minDate, maxDate };
  }, [benchmarkData, backtests, snapshots]);

  const strategyOptions: StrategySummary[] = useMemo(() => {
    if (!commonView) return [];
    const entryColors = resolveEntryColors(commonView.entries);
    return commonView.entries.map((entry) => ({
      key: entry.ticker,
      label: entry.label,
      color: entryColors.get(entry.ticker) ?? '#94a3b8',
      metrics: entry.metrics,
      rebalanceCount:
        entry.kind === 'backtest' && entry.rebalance_count > 0 ? entry.rebalance_count : null,
    }));
  }, [commonView]);

  const backtestKeys = useMemo(() => new Set(backtests.map(backtestKey)), [backtests]);

  const handleToggleChartSeries = useCallback(
    (key: string) => {
      const wasHidden = Boolean(hiddenSeriesRef.current[key]);
      const nextHidden = { ...hiddenSeriesRef.current, [key]: !wasHidden };
      setHiddenSeries(nextHidden);

      if (wasHidden) {
        if (backtestKeys.has(key)) {
          setSelectedStrategyKey(key);
          setRebalanceFilterState((prev) => (prev?.kind === 'initial_url' ? null : prev));
        }
      } else {
        setSelectedStrategyKey((prev) => (prev === key ? null : prev));
      }
    },
    [backtestKeys]
  );

  const handleSaveBasePortfolio = useCallback(
    (
      draft: Portfolio,
      editingKey?: string | null
    ): { ok: true } | { ok: false; error: string } => {
      const outcome = saveBasePortfolio(draft, editingKey);
      if (!outcome.ok) return outcome;
      applyBacktestRekeys(outcome.rekeyedBacktests);
      setConfig((prev) => ({ ...prev, selectedPortfolioKey: outcome.savedKey }));
      return { ok: true };
    },
    [saveBasePortfolio, applyBacktestRekeys]
  );

  const handleDeleteBasePortfolio = useCallback(
    (target: Portfolio) => {
      const targetKey = portfolioKey(target);
      const { removedBacktestKeys, fallbackPortfolioKey } = deleteBasePortfolio(target);
      if (removedBacktestKeys.size > 0) {
        setHiddenSeries((prev) => {
          const next = { ...prev };
          for (const key of removedBacktestKeys) delete next[key];
          return next;
        });
        setActiveBacktestKey((prev) => (prev && removedBacktestKeys.has(prev) ? null : prev));
        setSelectedStrategyKey((prev) => (prev && removedBacktestKeys.has(prev) ? null : prev));
      }
      setConfig((prev) =>
        prev.selectedPortfolioKey === targetKey
          ? { ...prev, selectedPortfolioKey: fallbackPortfolioKey }
          : prev
      );
    },
    [deleteBasePortfolio]
  );

  const handleRemoveBacktest = useCallback(
    (targetKey: string) => {
      removeActiveBacktest(targetKey);
      setHiddenSeries((prev) => {
        const next = { ...prev };
        delete next[targetKey];
        return next;
      });
      setActiveBacktestKey((prev) => (prev === targetKey ? null : prev));
      setSelectedStrategyKey((prev) => (prev === targetKey ? null : prev));
    },
    [removeActiveBacktest]
  );

  const handleSaveStrategy = useCallback(
    (strategy: Strategy) => {
      const { saved, isNew } = saveStrategy(strategy);
      const savedKey = strategyKey(saved);
      if (isNew) {
        setConfig((prev) => {
          if (prev.strategies.some((s) => strategyKey(s) === savedKey)) return prev;
          return { ...prev, strategies: [...prev.strategies, saved] };
        });
      }
    },
    [saveStrategy]
  );

  const handleDeleteStrategy = useCallback(
    (targetKey: string) => {
      if (!deleteStrategy(targetKey)) return;
      setConfig((prev) => ({
        ...prev,
        strategies: prev.strategies.filter((s) => strategyKey(s) !== targetKey),
      }));
    },
    [deleteStrategy]
  );

  const handleToggleRebalances = useCallback(() => {
    setShowRebalances((prev) => !prev);
  }, []);

  const visibleStrategyOptions = useMemo(
    () => strategyOptions.filter((s) => !hiddenSeries[s.key]),
    [strategyOptions, hiddenSeries]
  );

  const selectedStrategy = useMemo(() => {
    if (visibleStrategyOptions.length === 0) return null;
    if (selectedStrategyKey) {
      const explicit = visibleStrategyOptions.find((s) => s.key === selectedStrategyKey);
      if (explicit) return explicit;
    }
    const visibleBacktests = visibleStrategyOptions.filter((s) => backtestKeys.has(s.key));
    const candidates = visibleBacktests.length > 0 ? visibleBacktests : visibleStrategyOptions;
    return candidates.reduce((best, cur) =>
      cur.metrics.sharpe_ratio > best.metrics.sharpe_ratio ? cur : best
    );
  }, [visibleStrategyOptions, selectedStrategyKey, backtestKeys]);

  const selectedSnapshot = selectedStrategy ? snapshots[selectedStrategy.key] : undefined;

  const selectedRebalancePortfolio: PortfolioResult | null = useMemo(() => {
    if (!commonView || !selectedStrategy) return null;
    const entry = commonView.entries.find((e) => e.ticker === selectedStrategy.key);
    if (!entry) return null;
    if (entry.kind === 'backtest') {
      return {
        label: entry.label,
        allocations: entry.allocations,
        rebalance_count: entry.rebalance_count,
        rebalance_events: entry.rebalance_events,
        ...(entry.realized_gains ? { realized_gains: entry.realized_gains } : {}),
        ...(entry.tax_drag_summary ? { tax_drag_summary: entry.tax_drag_summary } : {}),
        ...(entry.strategies && entry.strategies.length > 0 ? { strategies: entry.strategies } : {}),
        ...(entry.strategy_telemetry && entry.strategy_telemetry.length > 0
          ? { strategy_telemetry: entry.strategy_telemetry }
          : {}),
        expense_ratio_pct: entry.expense_ratio_pct,
        metrics: entry.metrics,
      };
    }
    return {
      label: entry.label,
      allocations: entry.allocations ?? [{ ticker: entry.ticker, weight: 100 }],
      rebalance_count: 0,
      rebalance_events: [],
      expense_ratio_pct: entry.expense_ratio_pct,
      metrics: entry.metrics,
    };
  }, [commonView, selectedStrategy]);

  const selectedExposureFlags = useMemo(() => {
    let hasVolTargeting = false;
    let hasLeverage = false;
    let hasRiskParity = false;

    const visitPortfolio = (portfolio: Portfolio): void => {
      for (const s of portfolio.strategies ?? []) {
        if (s.kind === 'volatility_targeting') hasVolTargeting = true;
        if (s.kind === 'leverage') hasLeverage = true;
        if (s.kind === 'risk_parity') hasRiskParity = true;
      }
      for (const slice of portfolio.slices) {
        if (slice.kind === 'portfolio') visitPortfolio(slice.portfolio);
      }
    };

    const selectedBt = selectedStrategy
      ? backtests.find((bt) => backtestKey(bt) === selectedStrategy.key)
      : undefined;
    if (selectedBt) {
      visitPortfolio(selectedBt.portfolio);
      for (const s of selectedBt.overlay_strategies) {
        if (s.kind === 'volatility_targeting') hasVolTargeting = true;
        if (s.kind === 'leverage') hasLeverage = true;
        if (s.kind === 'risk_parity') hasRiskParity = true;
      }
    }

    for (const name of selectedRebalancePortfolio?.strategies ?? []) {
      const kind = classifyStrategyVisualKind(name);
      if (kind === 'vol_targeting') hasVolTargeting = true;
      if (kind === 'risk_parity') hasRiskParity = true;
      if (/^(?:fixed\s+(?:leverage|debt)|max\s+leverage)\b/i.test(name.trim())) {
        hasLeverage = true;
      }
    }

    return { hasVolTargeting, hasLeverage, hasRiskParity };
  }, [selectedStrategy, backtests, selectedRebalancePortfolio?.strategies]);

  const taxSettings = useMemo(() => parseTaxSettings(taxInputs), [taxInputs]);

  const activeRebalancePortfolioKey = selectedStrategy?.key ?? '';

  const handleSelectStrategyKey = useCallback(
    (nextKey: string | null) => {
      setSelectedStrategyKey(nextKey);
      if (nextKey !== activeRebalancePortfolioKey) {
        setRebalanceFilterState((prev) => (prev?.kind === 'initial_url' ? null : prev));
      }
    },
    [activeRebalancePortfolioKey]
  );

  const activeRebalanceFilter: RebalanceEventFilter = useMemo(() => {
    if (!selectedRebalancePortfolio || !rebalanceFilterState) {
      return EMPTY_REBALANCE_FILTER;
    }
    const validStrategies = extractRebalanceStrategyOptions(
      selectedRebalancePortfolio.rebalance_events,
      selectedRebalancePortfolio.strategies
    );
    if (rebalanceFilterState.kind === 'initial_url') {
      if (selectedStrategyKey !== initialStore.initialSelectedStrategyKey) {
        return EMPTY_REBALANCE_FILTER;
      }
      const strategy = validStrategies.some((opt) => opt.strategy === rebalanceFilterState.strategy)
        ? rebalanceFilterState.strategy
        : null;
      return {
        ...EMPTY_REBALANCE_FILTER,
        strategy,
      };
    }
    if (rebalanceFilterState.portfolioKey !== activeRebalancePortfolioKey) {
      return EMPTY_REBALANCE_FILTER;
    }
    const raw = rebalanceFilterState.filter;
    const strategy =
      raw.strategy && validStrategies.some((opt) => opt.strategy === raw.strategy)
        ? raw.strategy
        : null;
    const validTickers = new Set(selectedRebalancePortfolio.allocations.map((a) => a.ticker));
    const ticker = raw.ticker && validTickers.has(raw.ticker) ? raw.ticker : null;
    return {
      strategy,
      tradeSide: raw.tradeSide,
      ticker,
    };
  }, [
    selectedRebalancePortfolio,
    rebalanceFilterState,
    activeRebalancePortfolioKey,
    selectedStrategyKey,
    initialStore.initialSelectedStrategyKey,
  ]);

  const urlStrategyFilter: string | null = selectedRebalancePortfolio
    ? activeRebalanceFilter.strategy
    : rebalanceFilterState?.kind === 'initial_url' &&
        selectedStrategyKey === initialStore.initialSelectedStrategyKey
      ? rebalanceFilterState.strategy
      : null;

  const currentSearch = useMemo(() => {
    const params = buildChartSearchParams(
      allSeriesKeys,
      hiddenSeries,
      scale,
      showRebalances,
      chartDateRange,
      backtests,
      selectedStrategyKey ?? (urlStrategyFilter ? (selectedStrategy?.key ?? null) : null),
      urlStrategyFilter
    );
    const qs = params.toString();
    return qs ? `?${qs}` : '';
  }, [
    allSeriesKeys,
    hiddenSeries,
    scale,
    showRebalances,
    chartDateRange,
    backtests,
    selectedStrategyKey,
    selectedStrategy?.key,
    urlStrategyFilter,
  ]);

  // Keep browser URL query parameters (?d=...) in sync across all pages without re-compressing
  useEffect(() => {
    const url = new URL(window.location.href);
    url.search = currentSearch;
    window.history.replaceState(null, '', url.toString());
  }, [currentSearch]);

  const selectedRebalanceEvents = useMemo(() => {
    if (
      !selectedRebalancePortfolio ||
      !pinnedRebalancesState ||
      pinnedRebalancesState.portfolioKey !== activeRebalancePortfolioKey
    ) {
      return [];
    }
    const pinnedSet = new Set(pinnedRebalancesState.dates);
    return selectedRebalancePortfolio.rebalance_events.filter((ev) => pinnedSet.has(ev.date));
  }, [selectedRebalancePortfolio, pinnedRebalancesState, activeRebalancePortfolioKey]);

  const selectedRebalanceDates = useMemo(
    () => selectedRebalanceEvents.map((ev) => ev.date),
    [selectedRebalanceEvents]
  );

  const chartStrategyFilterOptions = useMemo(() => {
    if (!selectedRebalancePortfolio) return [];
    return extractRebalanceStrategyOptions(
      selectedRebalancePortfolio.rebalance_events,
      selectedRebalancePortfolio.strategies
    ).filter((opt) => {
      const kind = classifyStrategyVisualKind(opt.strategy);
      return kind !== 'vol_targeting' && kind !== 'risk_parity';
    });
  }, [selectedRebalancePortfolio]);

  const rebalanceChartMarkers: RebalanceChartMarkers = useMemo(() => {
    if (!selectedRebalancePortfolio) {
      return {
        events: [],
        strategyLabel: null,
        strategyVisualKind: 'discrete',
        tradeSide: 'all',
        ticker: null,
        selectedEvents: [],
        telemetry: [],
      };
    }
    const events = filterRebalanceEvents(
      selectedRebalancePortfolio.rebalance_events,
      activeRebalanceFilter,
      selectedRebalancePortfolio.strategies
    );
    return {
      events,
      strategyLabel: activeRebalanceFilter.strategy,
      strategyVisualKind: classifyStrategyVisualKind(activeRebalanceFilter.strategy),
      tradeSide: activeRebalanceFilter.tradeSide,
      ticker: activeRebalanceFilter.ticker,
      selectedEvents: selectedRebalanceEvents,
      telemetry: selectedRebalancePortfolio.strategy_telemetry ?? [],
    };
  }, [selectedRebalancePortfolio, activeRebalanceFilter, selectedRebalanceEvents]);

  const handleChangeRebalanceFilter = useCallback(
    (next: RebalanceEventFilter) => {
      if (!activeRebalancePortfolioKey) {
        setRebalanceFilterState(null);
        return;
      }
      setRebalanceFilterState({
        kind: 'scoped',
        portfolioKey: activeRebalancePortfolioKey,
        filter: next,
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleToggleRebalanceEvent = useCallback(
    (ev: RebalanceEvent) => {
      if (!activeRebalancePortfolioKey) return;
      setPinnedRebalancesState((prev) => {
        const existing =
          prev && prev.portfolioKey === activeRebalancePortfolioKey ? prev.dates : [];
        const nextDates = existing.includes(ev.date)
          ? existing.filter((d) => d !== ev.date)
          : [...existing, ev.date];
        return nextDates.length > 0
          ? { portfolioKey: activeRebalancePortfolioKey, dates: nextDates }
          : null;
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleRemovePinnedRebalance = useCallback(
    (date: string) => {
      setPinnedRebalancesState((prev) => {
        if (!prev || prev.portfolioKey !== activeRebalancePortfolioKey) return prev;
        const nextDates = prev.dates.filter((d) => d !== date);
        return nextDates.length > 0 ? { ...prev, dates: nextDates } : null;
      });
    },
    [activeRebalancePortfolioKey]
  );

  const telemetryChartDates = useMemo(
    () => downsampleSeries(commonView?.series ?? []).map((pt) => pt.date),
    [commonView?.series]
  );

  const chartView: CommonBacktestView | null = useMemo(() => {
    if (!commonView) return null;
    if (!selectedRebalancePortfolio) return commonView;
    return {
      ...commonView,
      activeRebalanceDates: selectedRebalancePortfolio.rebalance_events.map((e) => e.date),
      activeRebalanceCount: selectedRebalancePortfolio.rebalance_count,
    };
  }, [commonView, selectedRebalancePortfolio]);

  const activeAvgRfPct = useMemo(() => {
    if (!commonView) return undefined;
    let sum = 0;
    let count = 0;
    for (const pt of commonView.series) {
      if (typeof pt.rf_pct === 'number' && Number.isFinite(pt.rf_pct)) {
        sum += pt.rf_pct;
        count += 1;
      }
    }
    return count > 0 ? sum / count : undefined;
  }, [commonView]);

  const activeDcaSummary = useMemo(() => {
    if (selectedSnapshot?.dca_summary) {
      return selectedSnapshot.dca_summary;
    }
    for (const bt of backtests) {
      const key = backtestKey(bt);
      if (!hiddenSeries[key] && snapshots[key]?.dca_summary) {
        return snapshots[key].dca_summary;
      }
    }
    return undefined;
  }, [selectedSnapshot, backtests, hiddenSeries, snapshots]);

  // Coverage strip metadata: prefer the selected (or first visible) backtest snapshot,
  // falling back to the youngest visible benchmark ticker when only benchmarks are plotted.
  const windowStripMeta = useMemo(() => {
    let focusedSnap = selectedSnapshot;
    let focusedLabel = selectedSnapshot ? selectedStrategy?.label : undefined;

    if (!focusedSnap && activeBacktestKey && !hiddenSeries[activeBacktestKey]) {
      focusedSnap = snapshots[activeBacktestKey];
      focusedLabel = commonView?.entries.find((e) => e.ticker === activeBacktestKey)?.label;
    }

    if (!focusedSnap) {
      for (const bt of backtests) {
        const key = backtestKey(bt);
        if (!hiddenSeries[key] && snapshots[key]) {
          focusedSnap = snapshots[key];
          focusedLabel =
            commonView?.entries.find((e) => e.ticker === key)?.label ?? formatBacktestLabel(bt);
          break;
        }
      }
    }

    if (focusedSnap) {
      const rfRate = focusedSnap.risk_free_rate ?? benchmarkData?.risk_free_rate;
      const visibleBounds: VisibleSeriesStartBound[] = [];
      for (const bt of backtests) {
        const key = backtestKey(bt);
        const snap = snapshots[key];
        if (!hiddenSeries[key] && snap) {
          visibleBounds.push({
            startDate: snap.start_date,
            limitingTicker: snap.limiting_ticker ?? bt.portfolio.name,
            seriesLabel:
              commonView?.entries.find((e) => e.ticker === key)?.label ?? formatBacktestLabel(bt),
            isFocused: snap === focusedSnap,
          });
        }
      }
      for (const bench of benchmarkData?.benchmarks ?? []) {
        if (!hiddenSeries[bench.ticker]) {
          visibleBounds.push({
            startDate: bench.start_date,
            limitingTicker: bench.ticker,
            seriesLabel: bench.label,
            isFocused: false,
          });
        }
      }
      return {
        limitingTicker: focusedSnap.limiting_ticker,
        focusedPortfolioLabel: focusedLabel,
        chartStartLimiter: resolveChartStartLimiter(
          focusedSnap.start_date,
          visibleBounds,
          config.alignToBenchmarks
        ),
        tickerCoverage: focusedSnap.ticker_coverage ?? [],
        historicalRfUsed: rfRate ? rfRate.kind === 'historical' : true,
      };
    }

    const visibleBuiltIns = (benchmarkData?.benchmarks ?? []).filter((b) => !hiddenSeries[b.ticker]);
    const youngestBench =
      visibleBuiltIns.length > 0
        ? visibleBuiltIns.reduce((latest, cur) =>
            cur.start_date > latest.start_date ? cur : latest
          )
        : undefined;

    return {
      limitingTicker: youngestBench?.ticker,
      focusedPortfolioLabel: undefined,
      chartStartLimiter: null,
      tickerCoverage: [],
      historicalRfUsed: (benchmarkData?.risk_free_rate?.kind ?? 'historical') === 'historical',
    };
  }, [
    selectedSnapshot,
    selectedStrategy?.label,
    activeBacktestKey,
    hiddenSeries,
    snapshots,
    backtests,
    commonView?.entries,
    benchmarkData,
    config.alignToBenchmarks,
  ]);

  const builtInBenchmarks: BenchmarkResult[] = useMemo(
    () =>
      (commonView?.entries ?? []).filter(
        (entry): entry is Extract<SeriesEntry, { kind: 'benchmark' }> => entry.kind === 'benchmark'
      ),
    [commonView]
  );
  const selectedBacktest = selectedStrategy
    ? backtests.find((bt) => backtestKey(bt) === selectedStrategy.key)
    : undefined;
  const preferredBenchmarkTicker = selectedBacktest
    ? resolveBacktestBenchmarkTicker(selectedBacktest)
    : undefined;
  const refBenchmark = selectedBacktest
    ? (builtInBenchmarks.find((b) => b.ticker === preferredBenchmarkTicker) ??
        builtInBenchmarks.find((b) => b.ticker !== selectedStrategy?.key))
    : undefined;
  const refBenchLabel = refBenchmark?.ticker ?? preferredBenchmarkTicker ?? benchmarkTicker;

  return (
    <div className="min-h-screen bg-[#060a12] text-slate-100">
      {/* Subtle atmospheric gradient */}
      <div className="pointer-events-none fixed inset-x-0 top-0 h-80 bg-[radial-gradient(ellipse_at_top,_rgba(16,185,129,0.09),_transparent_65%)]" />

      {/* Top Navigation */}
      <header className="sticky top-0 z-30 border-b border-slate-800/80 bg-[#060a12]/85 backdrop-blur-md">
        <div className="mx-auto flex max-w-[1440px] items-center justify-between px-4 py-3.5 sm:px-6">
          <AppLink
            href={`/${currentSearch}`}
            onNavigate={() => navigateToPage('backtest', '/')}
            className="flex items-center gap-3 text-left transition hover:opacity-90"
          >
            <div className="flex h-9 w-9 items-center justify-center rounded-xl border border-emerald-500/40 bg-emerald-500/15 text-emerald-400 shadow-inner shadow-emerald-500/10">
              <TrendingUp className="h-5 w-5" />
            </div>
            <div>
              <h1 className="text-base font-bold tracking-tight text-white">
                Portfolio Backtester
              </h1>
              <p className="text-[11px] text-slate-400">
                Rust Engine · Cached Yahoo Finance Data · Composable Portfolios &amp; Strategies
              </p>
            </div>
          </AppLink>

          <div className="flex items-center gap-2.5">
            <button
              type="button"
              onClick={handleOpenCreateBacktest}
              className="inline-flex cursor-pointer items-center gap-1.5 rounded-xl bg-emerald-500 px-4 py-2 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99]"
            >
              <Plus className="h-4 w-4 stroke-[2.5]" />
              Create Backtest
            </button>

            <button
              type="button"
              onClick={() => void handleCopyShareLink()}
              title="Copy shareable link with your current page and enabled backtests"
              className={`inline-flex cursor-pointer items-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-semibold transition ${
                linkCopied
                  ? 'border-emerald-500/50 bg-emerald-500/15 text-emerald-300'
                  : 'border-slate-700/80 bg-slate-800/60 text-slate-200 hover:border-slate-600 hover:bg-slate-800 hover:text-white'
              }`}
            >
              {linkCopied ? (
                <>
                  <Check className="h-3.5 w-3.5" />
                  Link Copied
                </>
              ) : (
                <>
                  <Link2 className="h-3.5 w-3.5" />
                  Share Backtest Link
                </>
              )}
            </button>
          </div>
        </div>
      </header>

      {/* Main Layout: Left Sidebar Navigation + Page Content */}
      <div className="relative mx-auto flex max-w-[1440px] flex-col gap-6 px-4 py-6 sm:px-6 lg:flex-row lg:items-start">
        <aside className="w-full shrink-0 lg:sticky lg:top-20 lg:w-52">
          <nav
            aria-label="Main navigation"
            className="flex flex-row gap-1.5 rounded-2xl border border-slate-800/90 bg-slate-900/75 p-2 shadow-xl shadow-black/30 backdrop-blur lg:flex-col"
          >
            <AppLink
              href={`${pathForPage('backtest')}${currentSearch}`}
              aria-current={activePage === 'backtest' ? 'page' : undefined}
              onNavigate={() => navigateToPage('backtest')}
              className={`flex flex-1 items-center justify-between gap-2 rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'backtest'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <TrendingUp className="h-4 w-4" />
                Backtest
              </span>
            </AppLink>
            <AppLink
              href={`${pathForPage('portfolios')}${currentSearch}`}
              aria-current={activePage === 'portfolios' ? 'page' : undefined}
              onNavigate={() => navigateToPage('portfolios')}
              className={`flex flex-1 items-center justify-between gap-2 rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'portfolios'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <Layers className="h-4 w-4" />
                Portfolios
              </span>
              <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                {portfolios.length}
              </span>
            </AppLink>
            <AppLink
              href={`${pathForPage('strategies')}${currentSearch}`}
              aria-current={activePage === 'strategies' ? 'page' : undefined}
              onNavigate={() => navigateToPage('strategies')}
              className={`flex flex-1 items-center justify-between gap-2 rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'strategies'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <Activity className="h-4 w-4" />
                Strategies
              </span>
              <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                {strategies.length}
              </span>
            </AppLink>
          </nav>
        </aside>

        <main className="min-w-0 flex-1 space-y-6">
          {activePage === 'portfolios' && (
            <PortfoliosPage
              portfolios={portfolios}
              strategies={strategies}
              formState={portfolioFormState}
              onFormStateChange={setPortfolioFormState}
              onSavePortfolio={handleSaveBasePortfolio}
              onDeletePortfolio={handleDeleteBasePortfolio}
              onManageStrategies={() => navigateToPage('strategies')}
            />
          )}

          {activePage === 'strategies' && (
            <StrategyEditor
              strategies={strategies}
              portfolios={portfolios}
              onSaveStrategy={handleSaveStrategy}
              onDeleteStrategy={handleDeleteStrategy}
            />
          )}

          {activePage === 'backtest' && (
            <>
              <PortfolioBuilder
                config={config}
                onChange={setConfig}
                onRun={() => void handleRunBacktest()}
                loading={loadingBacktest}
                portfolios={pickerPortfolios}
                strategies={strategies}
                onDeleteStrategy={handleDeleteStrategy}
                onManagePortfolios={() => navigateToPage('portfolios')}
                onManageStrategies={() => navigateToPage('strategies')}
                expanded={builderExpanded}
                onExpandedChange={setBuilderExpanded}
              />

              <section className="space-y-6">
                {error && (
                  <div className="flex items-start gap-3 rounded-2xl border border-rose-500/40 bg-rose-500/10 p-4 text-sm text-rose-200">
                    <AlertCircle className="mt-0.5 h-5 w-5 shrink-0 text-rose-400" />
                    <div>
                      <p className="font-semibold text-rose-100">Backtest Error</p>
                      <p className="mt-0.5 text-xs text-rose-200/90">{error}</p>
                    </div>
                  </div>
                )}

                {!commonView && loading && (
                  <div className="flex h-72 flex-col items-center justify-center rounded-2xl border border-slate-800/80 bg-slate-900/50 text-center">
                    <div className="h-8 w-8 animate-spin rounded-full border-2 border-emerald-400 border-t-transparent" />
                    <p className="mt-4 text-sm font-medium text-slate-200">
                      Syncing daily history &amp; loading benchmarks…
                    </p>
                    <p className="mt-1 text-xs text-slate-500">
                      Fetching full daily closing prices from Yahoo Finance into cache
                    </p>
                  </div>
                )}

                {commonView && (
                  <>
                    <div
                      id="growth-chart-section"
                      className="scroll-mt-20 rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30"
                    >
                      <div className="mb-5 grid grid-cols-1 items-center gap-3 border-b border-slate-800/80 pb-4 md:grid-cols-[1fr_auto_1fr]">
                        <div className="flex w-full items-center justify-center md:justify-start">
                          {visibleStrategyOptions.length > 0 && selectedStrategy && (
                            <div className="flex w-full max-w-xs items-center gap-2">
                              <label
                                htmlFor="active-backtest-select"
                                className="shrink-0 text-[11px] font-semibold tracking-wider text-slate-400 uppercase"
                              >
                                Backtest
                              </label>
                              <div className="relative min-w-0 flex-1">
                                <span
                                  aria-hidden="true"
                                  className="pointer-events-none absolute top-1/2 left-2.5 h-2.5 w-2.5 -translate-y-1/2 rounded-full"
                                  style={{ backgroundColor: selectedStrategy.color }}
                                />
                                <select
                                  id="active-backtest-select"
                                  aria-label="Selected backtest"
                                  value={selectedStrategy.key}
                                  onChange={(e) => handleSelectStrategyKey(e.target.value)}
                                  className="w-full appearance-none truncate rounded-xl border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-7 font-mono text-xs font-medium text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                                >
                                  {(() => {
                                    const visibleBacktests = visibleStrategyOptions.filter((opt) =>
                                      backtestKeys.has(opt.key)
                                    );
                                    const visibleBenchmarks = visibleStrategyOptions.filter(
                                      (opt) => !backtestKeys.has(opt.key)
                                    );
                                    if (visibleBacktests.length > 0 && visibleBenchmarks.length > 0) {
                                      return (
                                        <>
                                          <optgroup label="Backtests">
                                            {visibleBacktests.map((opt) => (
                                              <option key={opt.key} value={opt.key}>
                                                {opt.label}
                                              </option>
                                            ))}
                                          </optgroup>
                                          <optgroup label="Benchmarks">
                                            {visibleBenchmarks.map((opt) => (
                                              <option key={opt.key} value={opt.key}>
                                                {opt.label}
                                              </option>
                                            ))}
                                          </optgroup>
                                        </>
                                      );
                                    }
                                    return visibleStrategyOptions.map((opt) => (
                                      <option key={opt.key} value={opt.key}>
                                        {opt.label}
                                      </option>
                                    ));
                                  })()}
                                </select>
                                <ChevronDown
                                  className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                                  aria-hidden="true"
                                />
                              </div>
                            </div>
                          )}
                        </div>

                        <div
                          role="tablist"
                          aria-label="Backtest view"
                          className="grid w-full max-w-sm grid-cols-2 gap-1.5 justify-self-center rounded-2xl border border-slate-700/80 bg-slate-950/90 p-1.5 shadow-inner shadow-black/40 md:min-w-[260px]"
                        >
                          <AppLink
                            href={`${pathForBacktestTab('chart')}${currentSearch}`}
                            role="tab"
                            id="backtest-tab-chart"
                            aria-selected={backtestTab === 'chart'}
                            aria-controls="backtest-panel-chart"
                            onNavigate={() => navigateToBacktestTab('chart')}
                            className={`inline-flex cursor-pointer items-center justify-center gap-2 rounded-xl px-5 py-2.5 text-sm font-semibold transition ${
                              backtestTab === 'chart'
                                ? 'bg-emerald-500 text-slate-950 shadow-md shadow-emerald-500/25'
                                : 'text-slate-300 hover:bg-slate-800/80 hover:text-white'
                            }`}
                          >
                            <TrendingUp className="h-4 w-4" aria-hidden="true" />
                            Chart
                          </AppLink>
                          <AppLink
                            href={`${pathForBacktestTab('data')}${currentSearch}`}
                            role="tab"
                            id="backtest-tab-data"
                            aria-selected={backtestTab === 'data'}
                            aria-controls="backtest-panel-data"
                            onNavigate={() => navigateToBacktestTab('data')}
                            className={`inline-flex cursor-pointer items-center justify-center gap-2 rounded-xl px-5 py-2.5 text-sm font-semibold transition ${
                              backtestTab === 'data'
                                ? 'bg-emerald-500 text-slate-950 shadow-md shadow-emerald-500/25'
                                : 'text-slate-300 hover:bg-slate-800/80 hover:text-white'
                            }`}
                          >
                            <BarChart3 className="h-4 w-4" aria-hidden="true" />
                            Data
                          </AppLink>
                        </div>

                        <div className="hidden md:block" aria-hidden="true" />
                      </div>

                      {selectedStrategy && (
                        <div className="mb-5 border-b border-slate-800/80 pb-5">
                          <StrategyKpiStrip
                            strategy={selectedStrategy}
                            referenceBenchmark={refBenchmark}
                            referenceLabel={refBenchLabel}
                            isMoneyWeighted={
                              dcaChartMode === 'dollar' &&
                              Boolean(selectedSnapshot?.dca_summary?.money_weighted_metrics)
                            }
                          />
                        </div>
                      )}

                      {backtestTab === 'chart' ? (
                        <div
                          role="tabpanel"
                          id="backtest-panel-chart"
                          aria-labelledby="backtest-tab-chart"
                        >
                          <EquityChart
                            className=""
                            data={chartView ?? commonView}
                            hidden={hiddenSeries}
                            onToggleSeries={handleToggleChartSeries}
                            scale={scale}
                            onChangeScale={setScale}
                            showRebalances={showRebalances}
                            onToggleRebalances={handleToggleRebalances}
                            activePortfolioKey={selectedStrategy?.key ?? activeBacktestKey ?? ''}
                            onRemoveBacktest={handleRemoveBacktest}
                            dcaSummary={activeDcaSummary}
                            dcaMode={dcaChartMode}
                            onChangeDcaMode={setDcaChartMode}
                            dateRange={chartDateRange}
                            availableDateBounds={availableDateBounds}
                            onChangeDateRange={setChartDateRange}
                            strategyFilter={
                              selectedRebalancePortfolio
                                ? {
                                    options: chartStrategyFilterOptions,
                                    totalEvents: selectedRebalancePortfolio.rebalance_events.length,
                                    selected: activeRebalanceFilter.strategy,
                                    onSelect: (strategy) =>
                                      handleChangeRebalanceFilter({
                                        ...activeRebalanceFilter,
                                        strategy,
                                      }),
                                  }
                                : undefined
                            }
                            rebalanceMarkers={rebalanceChartMarkers}
                            onRemoveSelectedEvent={handleRemovePinnedRebalance}
                            onClearSelectedEvents={() => setPinnedRebalancesState(null)}
                            onClearStrategyFilter={() =>
                              handleChangeRebalanceFilter({
                                ...activeRebalanceFilter,
                                strategy: null,
                              })
                            }
                            onClearTradeFilter={() =>
                              handleChangeRebalanceFilter({
                                ...activeRebalanceFilter,
                                tradeSide: 'all',
                                ticker: null,
                              })
                            }
                            onChangeTickerFilter={(ticker) =>
                              handleChangeRebalanceFilter({
                                ...activeRebalanceFilter,
                                ticker,
                              })
                            }
                          >
                            {selectedRebalancePortfolio && (
                              <ExposureAllocationSection
                                key={activeRebalancePortfolioKey}
                                className="mt-4"
                                portfolioLabel={selectedRebalancePortfolio.label}
                                telemetry={selectedRebalancePortfolio.strategy_telemetry ?? []}
                                chartDates={telemetryChartDates}
                                showLeverage={
                                  selectedExposureFlags.hasVolTargeting ||
                                  selectedExposureFlags.hasLeverage
                                }
                                showWeights={selectedExposureFlags.hasRiskParity}
                              />
                            )}
                            <DrawdownChart
                              className="mt-3"
                              data={commonView}
                              hidden={hiddenSeries}
                            />
                            <BacktestWindowStrip
                              startDate={commonView.start_date}
                              avgRfPct={activeAvgRfPct ?? commonView.risk_free_rate_pct}
                              historicalRfUsed={windowStripMeta.historicalRfUsed}
                              limitingTicker={windowStripMeta.limitingTicker}
                              focusedPortfolioLabel={windowStripMeta.focusedPortfolioLabel}
                              chartStartLimiter={windowStripMeta.chartStartLimiter}
                              tickerCoverage={windowStripMeta.tickerCoverage}
                            />
                          </EquityChart>
                        </div>
                      ) : (
                        <div
                          role="tabpanel"
                          id="backtest-panel-data"
                          aria-labelledby="backtest-tab-data"
                        >
                          <MetricsTable
                            className="-mx-5 -mb-5 overflow-hidden"
                            data={commonView}
                            hidden={hiddenSeries}
                            selectedKey={selectedStrategy?.key ?? ''}
                            onSelect={handleSelectStrategyKey}
                            isMoneyWeighted={dcaChartMode === 'dollar' && Boolean(activeDcaSummary)}
                          />
                        </div>
                      )}
                    </div>

                    {backtestTab === 'chart' ? (
                      <>
                        {selectedRebalancePortfolio && (
                          <RebalanceHistory
                            portfolio={selectedRebalancePortfolio}
                            filter={activeRebalanceFilter}
                            onChangeFilter={handleChangeRebalanceFilter}
                            selectedEventDates={selectedRebalanceDates}
                            onToggleEvent={handleToggleRebalanceEvent}
                            onClearSelectedEvents={() => setPinnedRebalancesState(null)}
                            taxSettings={taxSettings}
                          />
                        )}
                      </>
                    ) : (
                      selectedRebalancePortfolio && (
                        <TaxEstimateCard
                          portfolio={selectedRebalancePortfolio}
                          inputs={taxInputs}
                          onChangeInputs={setTaxInputs}
                        />
                      )
                    )}
                  </>
                )}
              </section>
            </>
          )}
        </main>
      </div>
    </div>
  );
}
