import {
  createContext,
  use,
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  type ReactNode,
} from 'react';
import {
  resolveChartStartLimiter,
  type VisibleSeriesStartBound,
} from '../components/BacktestWindowStrip';
import type { DcaChartMode } from '../components/EquityChart';
import type { TestRunConfig } from '../components/PortfolioBuilder';
import type { StrategySummary } from '../components/StrategyKpiStrip';
import {
  DEFAULT_RISK_FREE_RATE_PCT,
  usePortfolioStore,
  type BacktestCacheError,
  type InitialStoreData,
} from '../hooks/usePortfolioStore';
import {
  createDefaultPortfolioFormState,
  type PortfolioFormState,
} from '../lib/portfolioFormState';
import {
  DEFAULT_TAX_INPUTS,
  parseTaxSettings,
  type TaxEstimateInputs,
} from '../lib/taxEstimate';
import {
  buildChartSearchParams,
  DEFAULT_BENCHMARK_TICKER,
  parseBacktestTabFromPathname,
  parsePageFromPathname,
  pathForBacktestTab,
  pathForPage,
  type AppPage,
  type BacktestTab,
  type ChartScale,
} from '../lib/chartUrlState';
import {
  backtestKey,
  buildBaseViewFromBenchmarks,
  buildEmptyBaseView,
  collectUniqueBenchmarkTickers,
  combineBenchmarksResponses,
  mergeBacktestsIntoView,
  resolveBacktestBenchmarkTicker,
  type Backtest,
  type BacktestSnapshot,
  type Portfolio,
} from '../lib/portfolioStore';
import {
  classifyStrategyVisualKind,
  EMPTY_REBALANCE_FILTER,
  extractRebalanceStrategyOptions,
  filterRebalanceEvents,
  type RebalanceChartMarkers,
  type RebalanceEventFilter,
  type RebalanceStrategyFilterOption,
} from '../lib/rebalanceEvents';
import { formatBacktestLabel, portfolioKey, strategyKey } from '../lib/strategyStore';
import type {
  BenchmarkResult,
  BenchmarksResponse,
  CommonBacktestView,
  DcaSummary,
  PortfolioResult,
  PriceFeedRule,
  RebalanceEvent,
  SeriesEntry,
  Strategy,
  TickerCoverage,
} from '../types';
import { downsampleSeries, resolveEntryColors } from '../utils';

export type RebalanceFilterState =
  | {
      readonly kind: 'initial_url';
      readonly strategy: string;
      readonly selectedStrategyKey: string | null;
    }
  | { readonly kind: 'scoped'; readonly portfolioKey: string; readonly filter: RebalanceEventFilter }
  | null;

export interface PinnedRebalancesState {
  readonly portfolioKey: string;
  readonly dates: readonly string[];
}

export interface WorkspaceUiState {
  readonly activePage: AppPage;
  readonly backtestTab: BacktestTab;
  readonly config: TestRunConfig;
  readonly activeBacktestKey: string | null;
  readonly hiddenSeries: Record<string, boolean>;
  readonly scale: ChartScale;
  readonly chartDateRange: { readonly startDate: string; readonly endDate: string };
  readonly dcaChartMode: DcaChartMode;
  readonly showRebalances: boolean;
  readonly selectedStrategyKey: string | null;
  readonly taxInputs: TaxEstimateInputs;
  readonly rebalanceFilterState: RebalanceFilterState;
  readonly pinnedRebalancesState: PinnedRebalancesState | null;
  readonly builderExpanded: boolean;
  readonly portfolioFormState: PortfolioFormState;
}

export type WorkspaceUiAction =
  | { type: 'SET_ROUTE'; activePage: AppPage; backtestTab?: BacktestTab }
  | {
      type: 'SYNC_POPSTATE';
      activePage: AppPage;
      backtestTab: BacktestTab;
      hiddenSeries: Record<string, boolean>;
      selectedStrategyKey: string | null;
      selectedPortfolioKey: string;
      hydratedPortfolioKeys: ReadonlySet<string>;
      benchmarkTicker: string;
      scale: ChartScale;
      chartDateRange: { startDate: string; endDate: string };
      showRebalances: boolean;
      strategyFilter: string | null;
    }
  | {
      type: 'SET_CONFIG';
      updater: TestRunConfig | ((prev: TestRunConfig) => TestRunConfig);
    }
  | {
      type: 'SET_PORTFOLIO_FORM_STATE';
      updater: PortfolioFormState | ((prev: PortfolioFormState) => PortfolioFormState);
    }
  | { type: 'SET_BUILDER_EXPANDED'; expanded: boolean }
  | { type: 'SET_SCALE'; scale: ChartScale }
  | { type: 'SET_DATE_RANGE'; dateRange: { startDate: string; endDate: string } }
  | { type: 'SET_DCA_MODE'; mode: DcaChartMode }
  | { type: 'TOGGLE_REBALANCES' }
  | { type: 'SET_TAX_INPUTS'; inputs: TaxEstimateInputs }
  | { type: 'TOGGLE_SERIES'; key: string; isBacktest: boolean }
  | {
      type: 'SELECT_STRATEGY';
      nextKey: string | null;
      activePortfolioKey: string;
    }
  | {
      type: 'SET_REBALANCE_FILTER';
      portfolioKey: string;
      filter: RebalanceEventFilter;
    }
  | { type: 'TOGGLE_PINNED_EVENT'; portfolioKey: string; date: string }
  | { type: 'REMOVE_PINNED_EVENT'; portfolioKey: string; date: string }
  | { type: 'CLEAR_PINNED_EVENTS' }
  | {
      type: 'APPLY_RUN_RESULT';
      portfolioKey: string;
      backtestKey: string;
      benchmarkTicker: string;
    }
  | {
      type: 'REKEY_BACKTESTS';
      pairs: ReadonlyArray<readonly [string, string]>;
      savedPortfolioKey: string;
    }
  | {
      type: 'PRUNE_DELETED_PORTFOLIO';
      deletedPortfolioKey: string;
      fallbackPortfolioKey: string;
      removedBacktestKeys: ReadonlySet<string>;
    }
  | { type: 'REMOVE_BACKTEST'; targetKey: string }
  | { type: 'ATTACH_NEW_STRATEGY'; strategy: Strategy }
  | { type: 'DETACH_STRATEGY'; targetKey: string };

function createInitialWorkspaceUiState(initialStore: InitialStoreData): WorkspaceUiState {
  return {
    activePage: parsePageFromPathname(window.location.pathname),
    backtestTab: parseBacktestTabFromPathname(window.location.pathname),
    config: {
      selectedPortfolioKey: initialStore.selectedPortfolioKey,
      strategies: [],
      benchmarkTicker: initialStore.urlState.benchmarkTicker ?? DEFAULT_BENCHMARK_TICKER,
      alignToBenchmarks: true,
      initialCapital: '10000',
      riskFreeRate: { kind: 'historical' },
    },
    activeBacktestKey: null,
    hiddenSeries: initialStore.hidden,
    scale: initialStore.urlState.scale,
    chartDateRange: {
      startDate: initialStore.urlState.startDate ?? '',
      endDate: initialStore.urlState.endDate ?? '',
    },
    dcaChartMode: 'dollar',
    showRebalances: initialStore.urlState.showRebalances,
    selectedStrategyKey: initialStore.initialSelectedStrategyKey,
    taxInputs: DEFAULT_TAX_INPUTS,
    rebalanceFilterState: initialStore.urlState.strategyFilter
      ? {
          kind: 'initial_url',
          strategy: initialStore.urlState.strategyFilter,
          selectedStrategyKey: initialStore.initialSelectedStrategyKey,
        }
      : null,
    pinnedRebalancesState: null,
    builderExpanded: false,
    portfolioFormState: createDefaultPortfolioFormState(),
  };
}

/**
 * Pure atomic reducer for workspace UI state. Rekeying or deleting a backtest/portfolio updates
 * `hiddenSeries`, `activeBacktestKey`, `selectedStrategyKey`, `rebalanceFilterState`, and
 * `pinnedRebalancesState` in one transition without ref mirrors.
 */
export function workspaceUiReducer(
  state: WorkspaceUiState,
  action: WorkspaceUiAction
): WorkspaceUiState {
  switch (action.type) {
    case 'SET_ROUTE':
      return {
        ...state,
        activePage: action.activePage,
        ...(action.backtestTab !== undefined ? { backtestTab: action.backtestTab } : {}),
      };

    case 'SYNC_POPSTATE': {
      const keepSelectedPortfolio = action.hydratedPortfolioKeys.has(
        state.config.selectedPortfolioKey
      );
      return {
        ...state,
        activePage: action.activePage,
        backtestTab: action.backtestTab,
        activeBacktestKey: null,
        hiddenSeries: action.hiddenSeries,
        selectedStrategyKey: action.selectedStrategyKey,
        scale: action.scale,
        chartDateRange: action.chartDateRange,
        showRebalances: action.showRebalances,
        rebalanceFilterState: action.strategyFilter
          ? {
              kind: 'initial_url',
              strategy: action.strategyFilter,
              selectedStrategyKey: action.selectedStrategyKey,
            }
          : null,
        pinnedRebalancesState: null,
        config: {
          ...state.config,
          selectedPortfolioKey: keepSelectedPortfolio
            ? state.config.selectedPortfolioKey
            : action.selectedPortfolioKey,
          benchmarkTicker: action.benchmarkTicker,
        },
      };
    }

    case 'SET_CONFIG': {
      const next = typeof action.updater === 'function' ? action.updater(state.config) : action.updater;
      return next === state.config ? state : { ...state, config: next };
    }

    case 'SET_PORTFOLIO_FORM_STATE': {
      const next =
        typeof action.updater === 'function'
          ? action.updater(state.portfolioFormState)
          : action.updater;
      return next === state.portfolioFormState ? state : { ...state, portfolioFormState: next };
    }

    case 'SET_BUILDER_EXPANDED':
      return state.builderExpanded === action.expanded
        ? state
        : { ...state, builderExpanded: action.expanded };

    case 'SET_SCALE':
      return state.scale === action.scale ? state : { ...state, scale: action.scale };

    case 'SET_DATE_RANGE':
      return { ...state, chartDateRange: action.dateRange };

    case 'SET_DCA_MODE':
      return state.dcaChartMode === action.mode ? state : { ...state, dcaChartMode: action.mode };

    case 'TOGGLE_REBALANCES':
      return { ...state, showRebalances: !state.showRebalances };

    case 'SET_TAX_INPUTS':
      return { ...state, taxInputs: action.inputs };

    case 'TOGGLE_SERIES': {
      const wasHidden = Boolean(state.hiddenSeries[action.key]);
      const nextHidden = { ...state.hiddenSeries, [action.key]: !wasHidden };
      if (wasHidden) {
        return {
          ...state,
          hiddenSeries: nextHidden,
          ...(action.isBacktest
            ? {
                selectedStrategyKey: action.key,
                rebalanceFilterState:
                  state.rebalanceFilterState?.kind === 'initial_url'
                    ? null
                    : state.rebalanceFilterState,
              }
            : {}),
        };
      }
      return {
        ...state,
        hiddenSeries: nextHidden,
        selectedStrategyKey:
          state.selectedStrategyKey === action.key ? null : state.selectedStrategyKey,
      };
    }

    case 'SELECT_STRATEGY':
      return {
        ...state,
        selectedStrategyKey: action.nextKey,
        rebalanceFilterState:
          action.nextKey !== action.activePortfolioKey &&
          state.rebalanceFilterState?.kind === 'initial_url'
            ? null
            : state.rebalanceFilterState,
      };

    case 'SET_REBALANCE_FILTER':
      if (!action.portfolioKey) {
        return { ...state, rebalanceFilterState: null };
      }
      return {
        ...state,
        rebalanceFilterState: {
          kind: 'scoped',
          portfolioKey: action.portfolioKey,
          filter: action.filter,
        },
      };

    case 'TOGGLE_PINNED_EVENT': {
      if (!action.portfolioKey) return state;
      const existing =
        state.pinnedRebalancesState?.portfolioKey === action.portfolioKey
          ? state.pinnedRebalancesState.dates
          : [];
      const nextDates = existing.includes(action.date)
        ? existing.filter((d) => d !== action.date)
        : [...existing, action.date];
      return {
        ...state,
        pinnedRebalancesState:
          nextDates.length > 0 ? { portfolioKey: action.portfolioKey, dates: nextDates } : null,
      };
    }

    case 'REMOVE_PINNED_EVENT': {
      if (
        !state.pinnedRebalancesState ||
        state.pinnedRebalancesState.portfolioKey !== action.portfolioKey
      ) {
        return state;
      }
      const nextDates = state.pinnedRebalancesState.dates.filter((d) => d !== action.date);
      return {
        ...state,
        pinnedRebalancesState:
          nextDates.length > 0 ? { portfolioKey: action.portfolioKey, dates: nextDates } : null,
      };
    }

    case 'CLEAR_PINNED_EVENTS':
      return state.pinnedRebalancesState === null
        ? state
        : { ...state, pinnedRebalancesState: null };

    case 'APPLY_RUN_RESULT':
      return {
        ...state,
        config:
          state.config.selectedPortfolioKey === action.portfolioKey
            ? state.config
            : { ...state.config, selectedPortfolioKey: action.portfolioKey },
        activeBacktestKey: action.backtestKey,
        hiddenSeries: {
          ...state.hiddenSeries,
          [action.backtestKey]: false,
          [action.benchmarkTicker]: false,
        },
        selectedStrategyKey: action.backtestKey,
        rebalanceFilterState:
          state.rebalanceFilterState?.kind === 'initial_url' ? null : state.rebalanceFilterState,
      };

    case 'REKEY_BACKTESTS': {
      const map = new Map(action.pairs);
      let nextHidden = state.hiddenSeries;
      if (action.pairs.length > 0) {
        const copy = { ...state.hiddenSeries };
        let changed = false;
        for (const [oldKey, newKey] of action.pairs) {
          if (oldKey in state.hiddenSeries) {
            copy[newKey] = state.hiddenSeries[oldKey];
            delete copy[oldKey];
            changed = true;
          }
        }
        if (changed) nextHidden = copy;
      }
      const nextActive = state.activeBacktestKey
        ? (map.get(state.activeBacktestKey) ?? state.activeBacktestKey)
        : state.activeBacktestKey;
      const nextSelected = state.selectedStrategyKey
        ? (map.get(state.selectedStrategyKey) ?? state.selectedStrategyKey)
        : state.selectedStrategyKey;
      const nextFilter =
        state.rebalanceFilterState?.kind === 'scoped'
          ? {
              ...state.rebalanceFilterState,
              portfolioKey:
                map.get(state.rebalanceFilterState.portfolioKey) ??
                state.rebalanceFilterState.portfolioKey,
            }
          : state.rebalanceFilterState;
      const nextPinned = state.pinnedRebalancesState
        ? {
            ...state.pinnedRebalancesState,
            portfolioKey:
              map.get(state.pinnedRebalancesState.portfolioKey) ??
              state.pinnedRebalancesState.portfolioKey,
          }
        : null;

      return {
        ...state,
        hiddenSeries: nextHidden,
        activeBacktestKey: nextActive,
        selectedStrategyKey: nextSelected,
        rebalanceFilterState: nextFilter,
        pinnedRebalancesState: nextPinned,
        config: { ...state.config, selectedPortfolioKey: action.savedPortfolioKey },
      };
    }

    case 'PRUNE_DELETED_PORTFOLIO': {
      let nextHidden = state.hiddenSeries;
      if (action.removedBacktestKeys.size > 0) {
        const copy = { ...state.hiddenSeries };
        for (const key of action.removedBacktestKeys) delete copy[key];
        nextHidden = copy;
      }
      return {
        ...state,
        hiddenSeries: nextHidden,
        activeBacktestKey:
          state.activeBacktestKey && action.removedBacktestKeys.has(state.activeBacktestKey)
            ? null
            : state.activeBacktestKey,
        selectedStrategyKey:
          state.selectedStrategyKey && action.removedBacktestKeys.has(state.selectedStrategyKey)
            ? null
            : state.selectedStrategyKey,
        rebalanceFilterState:
          state.rebalanceFilterState?.kind === 'scoped' &&
          action.removedBacktestKeys.has(state.rebalanceFilterState.portfolioKey)
            ? null
            : state.rebalanceFilterState,
        pinnedRebalancesState:
          state.pinnedRebalancesState &&
          action.removedBacktestKeys.has(state.pinnedRebalancesState.portfolioKey)
            ? null
            : state.pinnedRebalancesState,
        config:
          state.config.selectedPortfolioKey === action.deletedPortfolioKey
            ? { ...state.config, selectedPortfolioKey: action.fallbackPortfolioKey }
            : state.config,
      };
    }

    case 'REMOVE_BACKTEST': {
      const nextHidden = { ...state.hiddenSeries };
      delete nextHidden[action.targetKey];
      return {
        ...state,
        hiddenSeries: nextHidden,
        activeBacktestKey:
          state.activeBacktestKey === action.targetKey ? null : state.activeBacktestKey,
        selectedStrategyKey:
          state.selectedStrategyKey === action.targetKey ? null : state.selectedStrategyKey,
        rebalanceFilterState:
          state.rebalanceFilterState?.kind === 'scoped' &&
          state.rebalanceFilterState.portfolioKey === action.targetKey
            ? null
            : state.rebalanceFilterState,
        pinnedRebalancesState:
          state.pinnedRebalancesState?.portfolioKey === action.targetKey
            ? null
            : state.pinnedRebalancesState,
      };
    }

    case 'ATTACH_NEW_STRATEGY': {
      const savedKey = strategyKey(action.strategy);
      if (state.config.strategies.some((s) => strategyKey(s) === savedKey)) return state;
      return {
        ...state,
        config: {
          ...state.config,
          strategies: [...state.config.strategies, action.strategy],
        },
      };
    }

    case 'DETACH_STRATEGY':
      return {
        ...state,
        config: {
          ...state.config,
          strategies: state.config.strategies.filter((s) => strategyKey(s) !== action.targetKey),
        },
      };
  }
}

export interface BacktestWorkspaceContextValue {
  readonly state: {
    readonly activePage: AppPage;
    readonly backtestTab: BacktestTab;
    readonly currentSearch: string;
    readonly portfolios: readonly Portfolio[];
    readonly pickerPortfolios: readonly Portfolio[];
    readonly backtests: readonly Backtest[];
    readonly backtestKeys: ReadonlySet<string>;
    readonly strategies: readonly Strategy[];
    readonly priceFeedOverrides: Readonly<Record<string, PriceFeedRule>>;
    readonly priceFeedsFromUrl: boolean;
    readonly loading: boolean;
    readonly loadingBacktest: boolean;
    readonly error: string | null;
    readonly backtestErrors: readonly BacktestCacheError[];
    readonly config: TestRunConfig;
    readonly builderExpanded: boolean;
    readonly portfolioFormState: PortfolioFormState;
    readonly hiddenSeries: Record<string, boolean>;
    readonly scale: ChartScale;
    readonly chartDateRange: { readonly startDate: string; readonly endDate: string };
    readonly dcaChartMode: DcaChartMode;
    readonly showRebalances: boolean;
    readonly activeBacktestKey: string | null;
    readonly taxInputs: TaxEstimateInputs;
    readonly taxSettings: ReturnType<typeof parseTaxSettings>;
    readonly commonView: CommonBacktestView | null;
    readonly chartView: CommonBacktestView | null;
    readonly availableDateBounds?: { readonly minDate: string; readonly maxDate: string };
    readonly visibleStrategyOptions: readonly StrategySummary[];
    readonly selectedStrategy: StrategySummary | null;
    readonly selectedSnapshot?: BacktestSnapshot;
    readonly selectedRebalancePortfolio: PortfolioResult | null;
    readonly activeRebalancePortfolioKey: string;
    readonly selectedExposureFlags: {
      readonly hasVolTargeting: boolean;
      readonly hasLeverage: boolean;
      readonly hasRiskParity: boolean;
    };
    readonly activeRebalanceFilter: RebalanceEventFilter;
    readonly chartStrategyFilterOptions: readonly RebalanceStrategyFilterOption[];
    readonly rebalanceChartMarkers: RebalanceChartMarkers;
    readonly selectedRebalanceDates: readonly string[];
    readonly telemetryChartDates: readonly string[];
    readonly activeAvgRfPct?: number;
    readonly activeDcaSummary?: DcaSummary;
    readonly windowStripMeta: {
      readonly limitingTicker?: string;
      readonly focusedPortfolioLabel?: string;
      readonly chartStartLimiter: ReturnType<typeof resolveChartStartLimiter>;
      readonly tickerCoverage: readonly TickerCoverage[];
      readonly historicalRfUsed: boolean;
    };
    readonly refBenchmark?: BenchmarkResult;
    readonly refBenchLabel: string;
  };
  readonly actions: {
    readonly navigateToPage: (page: AppPage, overridePath?: string) => void;
    readonly navigateToBacktestTab: (tab: BacktestTab) => void;
    readonly handleOpenCreateBacktest: () => void;
    readonly setConfig: (updater: TestRunConfig | ((prev: TestRunConfig) => TestRunConfig)) => void;
    readonly setBuilderExpanded: (expanded: boolean) => void;
    readonly setPortfolioFormState: (
      updater: PortfolioFormState | ((prev: PortfolioFormState) => PortfolioFormState)
    ) => void;
    readonly setScale: (scale: ChartScale) => void;
    readonly setChartDateRange: (dateRange: { startDate: string; endDate: string }) => void;
    readonly setDcaChartMode: (mode: DcaChartMode) => void;
    readonly handleToggleRebalances: () => void;
    readonly setTaxInputs: (inputs: TaxEstimateInputs) => void;
    readonly handleToggleChartSeries: (key: string) => void;
    readonly handleSelectStrategyKey: (nextKey: string | null) => void;
    readonly handleChangeRebalanceFilter: (next: RebalanceEventFilter) => void;
    readonly handleToggleRebalanceEvent: (ev: RebalanceEvent) => void;
    readonly handleRemovePinnedRebalance: (date: string) => void;
    readonly handleClearPinnedRebalances: () => void;
    readonly handleRunBacktest: () => Promise<void>;
    readonly handleSaveBasePortfolio: (
      draft: Portfolio,
      editingKey?: string | null
    ) => { ok: true } | { ok: false; error: string };
    readonly handleDeleteBasePortfolio: (target: Portfolio) => void;
    readonly handleRemoveBacktest: (targetKey: string) => void;
    readonly handleSaveStrategy: (strategy: Strategy) => void;
    readonly handleDeleteStrategy: (targetKey: string) => void;
    readonly handleSavePriceFeed: (
      targetSymbol: string,
      rule: PriceFeedRule,
      editingTarget?: string | null
    ) => { ok: true } | { ok: false; error: string };
    readonly handleDisableOrDeletePriceFeed: (targetSymbol: string) => void;
    readonly handleResetPriceFeed: (targetSymbol: string) => void;
    readonly handleResetAllPriceFeeds: () => void;
    readonly handleRestoreSavedPriceFeeds: () => void;
    readonly handleSaveSharedPriceFeeds: () => void;
    readonly retryFailedBacktests: (specKeys?: readonly string[]) => void;
  };
}

const BacktestWorkspaceContext = createContext<BacktestWorkspaceContextValue | null>(null);

export function useBacktestWorkspace(): BacktestWorkspaceContextValue {
  const ctx = use(BacktestWorkspaceContext);
  if (!ctx) {
    throw new Error('useBacktestWorkspace must be called inside <BacktestWorkspaceProvider>.');
  }
  return ctx;
}

export function BacktestWorkspaceProvider({ children }: { readonly children: ReactNode }) {
  const {
    initialStore,
    benchmarkTicker,
    fallbackBenchmarkTickers,
    benchmarkCacheByTicker,
    portfolios,
    pickerPortfolios,
    backtests,
    strategies,
    priceFeedOverrides,
    priceFeedsFromUrl,
    snapshots,
    loading,
    loadingBacktest,
    error,
    backtestErrors,
    retryFailedBacktests,
    runUserBacktest,
    saveBasePortfolio,
    deleteBasePortfolio,
    removeActiveBacktest,
    saveStrategy,
    deleteStrategy,
    savePriceFeed,
    disableOrDeletePriceFeed,
    resetPriceFeed,
    resetAllPriceFeeds,
    restoreSavedPriceFeeds,
    saveSharedPriceFeeds,
    hydrateFromUrlSearch,
  } = usePortfolioStore();

  const [ui, dispatchUi] = useReducer(workspaceUiReducer, initialStore, createInitialWorkspaceUiState);

  // Sync browser Back/Forward navigation across pathname, ?d= portfolios/backtests, and chart UI state
  useEffect(() => {
    const onPopState = () => {
      const hydrated = hydrateFromUrlSearch(window.location.search);
      dispatchUi({
        type: 'SYNC_POPSTATE',
        activePage: parsePageFromPathname(window.location.pathname),
        backtestTab: parseBacktestTabFromPathname(window.location.pathname),
        hiddenSeries: hydrated.hidden,
        selectedStrategyKey: hydrated.initialSelectedStrategyKey,
        selectedPortfolioKey: hydrated.selectedPortfolioKey,
        hydratedPortfolioKeys: new Set(hydrated.portfolios.map(portfolioKey)),
        benchmarkTicker: hydrated.urlState.benchmarkTicker ?? DEFAULT_BENCHMARK_TICKER,
        scale: hydrated.urlState.scale,
        chartDateRange: {
          startDate: hydrated.urlState.startDate ?? '',
          endDate: hydrated.urlState.endDate ?? '',
        },
        showRebalances: hydrated.urlState.showRebalances,
        strategyFilter: hydrated.urlState.strategyFilter,
      });
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, [hydrateFromUrlSearch]);

  const enabledBacktests = useMemo(
    () => backtests.filter((bt) => !ui.hiddenSeries[backtestKey(bt)]),
    [backtests, ui.hiddenSeries]
  );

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

  const backtestKeys = useMemo(() => new Set(backtests.map(backtestKey)), [backtests]);

  const navigateToPage = useCallback((page: AppPage, overridePath?: string) => {
    const targetPath = overridePath ?? pathForPage(page);
    if (window.location.pathname !== targetPath) {
      window.history.pushState(null, '', `${targetPath}${window.location.search}`);
    }
    dispatchUi({
      type: 'SET_ROUTE',
      activePage: page,
      ...(page === 'backtest' ? { backtestTab: parseBacktestTabFromPathname(targetPath) } : {}),
    });
  }, []);

  const navigateToBacktestTab = useCallback((tab: BacktestTab) => {
    const targetPath = pathForBacktestTab(tab);
    if (window.location.pathname !== targetPath) {
      window.history.pushState(null, '', `${targetPath}${window.location.search}`);
    }
    dispatchUi({ type: 'SET_ROUTE', activePage: 'backtest', backtestTab: tab });
  }, []);

  const handleOpenCreateBacktest = useCallback(() => {
    dispatchUi({ type: 'SET_BUILDER_EXPANDED', expanded: true });
    if (ui.activePage !== 'backtest') {
      navigateToPage('backtest');
    }
    window.requestAnimationFrame(() => {
      document
        .getElementById('custom-portfolio-builder')
        ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    });
  }, [ui.activePage, navigateToPage]);

  const handleRunBacktest = useCallback(async () => {
    const outcome = await runUserBacktest(ui.config);
    if (!outcome) return;

    dispatchUi({
      type: 'APPLY_RUN_RESULT',
      portfolioKey: outcome.portfolioKey,
      backtestKey: outcome.backtestKey,
      benchmarkTicker: outcome.benchmarkTicker,
    });
    if (ui.backtestTab !== 'chart') {
      navigateToBacktestTab('chart');
    }

    document
      .getElementById('growth-chart-section')
      ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }, [ui.config, ui.backtestTab, runUserBacktest, navigateToBacktestTab]);

  const commonView: CommonBacktestView | null = useMemo(() => {
    const hasHydratedBacktest = backtests.some((bt) => Boolean(snapshots[backtestKey(bt)]));
    if (!benchmarkData && !hasHydratedBacktest) return null;
    const baseView = benchmarkData
      ? buildBaseViewFromBenchmarks(benchmarkData)
      : buildEmptyBaseView(10000, DEFAULT_RISK_FREE_RATE_PCT);
    return mergeBacktestsIntoView(baseView, backtests, snapshots, {
      hidden: ui.hiddenSeries,
      alignToCommonWindow: ui.config.alignToBenchmarks,
      dcaMode: ui.dcaChartMode,
      dateRange: ui.chartDateRange,
      resolveBacktestLabel: (bt) => formatBacktestLabel(bt),
    });
  }, [
    benchmarkData,
    ui.config.alignToBenchmarks,
    backtests,
    snapshots,
    ui.hiddenSeries,
    ui.dcaChartMode,
    ui.chartDateRange,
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

  const visibleStrategyOptions = useMemo(
    () => strategyOptions.filter((s) => !ui.hiddenSeries[s.key]),
    [strategyOptions, ui.hiddenSeries]
  );

  const selectedStrategy = useMemo(() => {
    if (visibleStrategyOptions.length === 0) return null;
    if (ui.selectedStrategyKey) {
      const explicit = visibleStrategyOptions.find((s) => s.key === ui.selectedStrategyKey);
      if (explicit) return explicit;
    }
    const visibleBacktests = visibleStrategyOptions.filter((s) => backtestKeys.has(s.key));
    const candidates = visibleBacktests.length > 0 ? visibleBacktests : visibleStrategyOptions;
    return candidates.reduce((best, cur) =>
      cur.metrics.sharpe_ratio > best.metrics.sharpe_ratio ? cur : best
    );
  }, [visibleStrategyOptions, ui.selectedStrategyKey, backtestKeys]);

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
        ...(entry.strategy_metadata && entry.strategy_metadata.length > 0
          ? { strategy_metadata: entry.strategy_metadata }
          : {}),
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

    const metadata = selectedRebalancePortfolio?.strategy_metadata;
    if (metadata && metadata.length > 0) {
      for (const meta of metadata) {
        if (meta.kind === 'volatility_targeting') hasVolTargeting = true;
        if (meta.kind === 'leverage') hasLeverage = true;
        if (meta.kind === 'risk_parity') hasRiskParity = true;
      }
    } else {
      for (const name of selectedRebalancePortfolio?.strategies ?? []) {
        const kind = classifyStrategyVisualKind(name);
        if (kind === 'vol_targeting') hasVolTargeting = true;
        if (kind === 'risk_parity') hasRiskParity = true;
        if (/^(?:fixed\s+(?:leverage|debt)|max\s+leverage)\b/i.test(name.trim())) {
          hasLeverage = true;
        }
      }
    }

    return { hasVolTargeting, hasLeverage, hasRiskParity };
  }, [
    selectedStrategy,
    backtests,
    selectedRebalancePortfolio?.strategies,
    selectedRebalancePortfolio?.strategy_metadata,
  ]);

  const taxSettings = useMemo(() => parseTaxSettings(ui.taxInputs), [ui.taxInputs]);
  const activeRebalancePortfolioKey = selectedStrategy?.key ?? '';

  const activeRebalanceFilter: RebalanceEventFilter = useMemo(() => {
    if (!selectedRebalancePortfolio || !ui.rebalanceFilterState) {
      return EMPTY_REBALANCE_FILTER;
    }
    const validStrategies = extractRebalanceStrategyOptions(
      selectedRebalancePortfolio.rebalance_events,
      selectedRebalancePortfolio.strategies,
      selectedRebalancePortfolio.strategy_metadata
    );
    if (ui.rebalanceFilterState.kind === 'initial_url') {
      if (ui.selectedStrategyKey !== ui.rebalanceFilterState.selectedStrategyKey) {
        return EMPTY_REBALANCE_FILTER;
      }
      const initialStrategy = ui.rebalanceFilterState.strategy;
      const strategy = validStrategies.some((opt) => opt.strategy === initialStrategy)
        ? initialStrategy
        : null;
      return { ...EMPTY_REBALANCE_FILTER, strategy };
    }
    if (ui.rebalanceFilterState.portfolioKey !== activeRebalancePortfolioKey) {
      return EMPTY_REBALANCE_FILTER;
    }
    const raw = ui.rebalanceFilterState.filter;
    const strategy =
      raw.strategy && validStrategies.some((opt) => opt.strategy === raw.strategy)
        ? raw.strategy
        : null;
    const validTickers = new Set(selectedRebalancePortfolio.allocations.map((a) => a.ticker));
    const ticker = raw.ticker && validTickers.has(raw.ticker) ? raw.ticker : null;
    return { strategy, tradeSide: raw.tradeSide, ticker };
  }, [
    selectedRebalancePortfolio,
    ui.rebalanceFilterState,
    activeRebalancePortfolioKey,
    ui.selectedStrategyKey,
  ]);

  const urlStrategyFilter: string | null = selectedRebalancePortfolio
    ? activeRebalanceFilter.strategy
    : ui.rebalanceFilterState?.kind === 'initial_url' &&
        ui.selectedStrategyKey === ui.rebalanceFilterState.selectedStrategyKey
      ? ui.rebalanceFilterState.strategy
      : null;

  const currentSearch = useMemo(() => {
    const params = buildChartSearchParams(
      activeBenchmarkTickers,
      ui.hiddenSeries,
      ui.scale,
      ui.showRebalances,
      ui.chartDateRange,
      backtests,
      ui.selectedStrategyKey ?? (urlStrategyFilter ? (selectedStrategy?.key ?? null) : null),
      urlStrategyFilter,
      priceFeedOverrides
    );
    const qs = params.toString();
    return qs ? `?${qs}` : '';
  }, [
    activeBenchmarkTickers,
    ui.hiddenSeries,
    ui.scale,
    ui.showRebalances,
    ui.chartDateRange,
    backtests,
    ui.selectedStrategyKey,
    selectedStrategy?.key,
    urlStrategyFilter,
    priceFeedOverrides,
  ]);

  useEffect(() => {
    const url = new URL(window.location.href);
    if (url.search !== currentSearch) {
      url.search = currentSearch;
      window.history.replaceState(null, '', url.toString());
    }
  }, [currentSearch]);

  const selectedRebalanceEvents = useMemo(() => {
    if (
      !selectedRebalancePortfolio ||
      !ui.pinnedRebalancesState ||
      ui.pinnedRebalancesState.portfolioKey !== activeRebalancePortfolioKey
    ) {
      return [];
    }
    const pinnedSet = new Set(ui.pinnedRebalancesState.dates);
    return selectedRebalancePortfolio.rebalance_events.filter((ev) => pinnedSet.has(ev.date));
  }, [selectedRebalancePortfolio, ui.pinnedRebalancesState, activeRebalancePortfolioKey]);

  const selectedRebalanceDates = useMemo(
    () => selectedRebalanceEvents.map((ev) => ev.date),
    [selectedRebalanceEvents]
  );

  const chartStrategyFilterOptions = useMemo(() => {
    if (!selectedRebalancePortfolio) return [];
    return extractRebalanceStrategyOptions(
      selectedRebalancePortfolio.rebalance_events,
      selectedRebalancePortfolio.strategies,
      selectedRebalancePortfolio.strategy_metadata
    ).filter((opt) => {
      const kind =
        opt.visualKind ??
        classifyStrategyVisualKind(opt.strategy, selectedRebalancePortfolio.strategy_metadata);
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
      strategyVisualKind: classifyStrategyVisualKind(
        activeRebalanceFilter.strategy,
        selectedRebalancePortfolio.strategy_metadata
      ),
      tradeSide: activeRebalanceFilter.tradeSide,
      ticker: activeRebalanceFilter.ticker,
      selectedEvents: selectedRebalanceEvents,
      telemetry: selectedRebalancePortfolio.strategy_telemetry ?? [],
    };
  }, [selectedRebalancePortfolio, activeRebalanceFilter, selectedRebalanceEvents]);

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
      if (!ui.hiddenSeries[key] && snapshots[key]?.dca_summary) {
        return snapshots[key].dca_summary;
      }
    }
    return undefined;
  }, [selectedSnapshot, backtests, ui.hiddenSeries, snapshots]);

  const windowStripMeta = useMemo(() => {
    let focusedSnap = selectedSnapshot;
    let focusedLabel = selectedSnapshot ? selectedStrategy?.label : undefined;

    if (!focusedSnap && ui.activeBacktestKey && !ui.hiddenSeries[ui.activeBacktestKey]) {
      focusedSnap = snapshots[ui.activeBacktestKey];
      focusedLabel = commonView?.entries.find((e) => e.ticker === ui.activeBacktestKey)?.label;
    }

    if (!focusedSnap) {
      for (const bt of backtests) {
        const key = backtestKey(bt);
        if (!ui.hiddenSeries[key] && snapshots[key]) {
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
        if (!ui.hiddenSeries[key] && snap) {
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
        if (!ui.hiddenSeries[bench.ticker]) {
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
          ui.config.alignToBenchmarks
        ),
        tickerCoverage: focusedSnap.ticker_coverage ?? [],
        historicalRfUsed: rfRate ? rfRate.kind === 'historical' : true,
      };
    }

    const visibleBuiltIns = (benchmarkData?.benchmarks ?? []).filter(
      (b) => !ui.hiddenSeries[b.ticker]
    );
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
    ui.activeBacktestKey,
    ui.hiddenSeries,
    snapshots,
    backtests,
    commonView?.entries,
    benchmarkData,
    ui.config.alignToBenchmarks,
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

  const setConfig = useCallback(
    (updater: TestRunConfig | ((prev: TestRunConfig) => TestRunConfig)) => {
      dispatchUi({ type: 'SET_CONFIG', updater });
    },
    []
  );
  const setBuilderExpanded = useCallback((expanded: boolean) => {
    dispatchUi({ type: 'SET_BUILDER_EXPANDED', expanded });
  }, []);
  const setPortfolioFormState = useCallback(
    (updater: PortfolioFormState | ((prev: PortfolioFormState) => PortfolioFormState)) => {
      dispatchUi({ type: 'SET_PORTFOLIO_FORM_STATE', updater });
    },
    []
  );
  const setScale = useCallback((scale: ChartScale) => {
    dispatchUi({ type: 'SET_SCALE', scale });
  }, []);
  const setChartDateRange = useCallback((dateRange: { startDate: string; endDate: string }) => {
    dispatchUi({ type: 'SET_DATE_RANGE', dateRange });
  }, []);
  const setDcaChartMode = useCallback((mode: DcaChartMode) => {
    dispatchUi({ type: 'SET_DCA_MODE', mode });
  }, []);
  const handleToggleRebalances = useCallback(() => {
    dispatchUi({ type: 'TOGGLE_REBALANCES' });
  }, []);
  const setTaxInputs = useCallback((inputs: TaxEstimateInputs) => {
    dispatchUi({ type: 'SET_TAX_INPUTS', inputs });
  }, []);

  const handleToggleChartSeries = useCallback(
    (key: string) => {
      dispatchUi({ type: 'TOGGLE_SERIES', key, isBacktest: backtestKeys.has(key) });
    },
    [backtestKeys]
  );

  const handleSelectStrategyKey = useCallback(
    (nextKey: string | null) => {
      dispatchUi({
        type: 'SELECT_STRATEGY',
        nextKey,
        activePortfolioKey: activeRebalancePortfolioKey,
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleChangeRebalanceFilter = useCallback(
    (next: RebalanceEventFilter) => {
      dispatchUi({
        type: 'SET_REBALANCE_FILTER',
        portfolioKey: activeRebalancePortfolioKey,
        filter: next,
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleToggleRebalanceEvent = useCallback(
    (ev: RebalanceEvent) => {
      dispatchUi({
        type: 'TOGGLE_PINNED_EVENT',
        portfolioKey: activeRebalancePortfolioKey,
        date: ev.date,
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleRemovePinnedRebalance = useCallback(
    (date: string) => {
      dispatchUi({
        type: 'REMOVE_PINNED_EVENT',
        portfolioKey: activeRebalancePortfolioKey,
        date,
      });
    },
    [activeRebalancePortfolioKey]
  );

  const handleClearPinnedRebalances = useCallback(() => {
    dispatchUi({ type: 'CLEAR_PINNED_EVENTS' });
  }, []);

  const handleSaveBasePortfolio = useCallback(
    (
      draft: Portfolio,
      editingKey?: string | null
    ): { ok: true } | { ok: false; error: string } => {
      const outcome = saveBasePortfolio(draft, editingKey);
      if (!outcome.ok) return outcome;
      dispatchUi({
        type: 'REKEY_BACKTESTS',
        pairs: outcome.rekeyedBacktests,
        savedPortfolioKey: outcome.savedKey,
      });
      return { ok: true };
    },
    [saveBasePortfolio]
  );

  const handleDeleteBasePortfolio = useCallback(
    (target: Portfolio) => {
      const deletedPortfolioKey = portfolioKey(target);
      const { removedBacktestKeys, fallbackPortfolioKey } = deleteBasePortfolio(target);
      dispatchUi({
        type: 'PRUNE_DELETED_PORTFOLIO',
        deletedPortfolioKey,
        fallbackPortfolioKey,
        removedBacktestKeys,
      });
    },
    [deleteBasePortfolio]
  );

  const handleRemoveBacktest = useCallback(
    (targetKey: string) => {
      removeActiveBacktest(targetKey);
      dispatchUi({ type: 'REMOVE_BACKTEST', targetKey });
    },
    [removeActiveBacktest]
  );

  const handleSaveStrategy = useCallback(
    (strategy: Strategy) => {
      const { saved, isNew } = saveStrategy(strategy);
      if (isNew) {
        dispatchUi({ type: 'ATTACH_NEW_STRATEGY', strategy: saved });
      }
    },
    [saveStrategy]
  );

  const handleDeleteStrategy = useCallback(
    (targetKey: string) => {
      if (!deleteStrategy(targetKey)) return;
      dispatchUi({ type: 'DETACH_STRATEGY', targetKey });
    },
    [deleteStrategy]
  );

  const value: BacktestWorkspaceContextValue = {
    state: {
      activePage: ui.activePage,
      backtestTab: ui.backtestTab,
      currentSearch,
      portfolios,
      pickerPortfolios,
      backtests,
      backtestKeys,
      strategies,
      priceFeedOverrides,
      priceFeedsFromUrl,
      loading,
      loadingBacktest,
      error,
      backtestErrors,
      config: ui.config,
      builderExpanded: ui.builderExpanded,
      portfolioFormState: ui.portfolioFormState,
      hiddenSeries: ui.hiddenSeries,
      scale: ui.scale,
      chartDateRange: ui.chartDateRange,
      dcaChartMode: ui.dcaChartMode,
      showRebalances: ui.showRebalances,
      activeBacktestKey: ui.activeBacktestKey,
      taxInputs: ui.taxInputs,
      taxSettings,
      commonView,
      chartView,
      availableDateBounds,
      visibleStrategyOptions,
      selectedStrategy,
      selectedSnapshot,
      selectedRebalancePortfolio,
      activeRebalancePortfolioKey,
      selectedExposureFlags,
      activeRebalanceFilter,
      chartStrategyFilterOptions,
      rebalanceChartMarkers,
      selectedRebalanceDates,
      telemetryChartDates,
      activeAvgRfPct,
      activeDcaSummary,
      windowStripMeta,
      refBenchmark,
      refBenchLabel,
    },
    actions: {
      navigateToPage,
      navigateToBacktestTab,
      handleOpenCreateBacktest,
      setConfig,
      setBuilderExpanded,
      setPortfolioFormState,
      setScale,
      setChartDateRange,
      setDcaChartMode,
      handleToggleRebalances,
      setTaxInputs,
      handleToggleChartSeries,
      handleSelectStrategyKey,
      handleChangeRebalanceFilter,
      handleToggleRebalanceEvent,
      handleRemovePinnedRebalance,
      handleClearPinnedRebalances,
      handleRunBacktest,
      handleSaveBasePortfolio,
      handleDeleteBasePortfolio,
      handleRemoveBacktest,
      handleSaveStrategy,
      handleDeleteStrategy,
      handleSavePriceFeed: savePriceFeed,
      handleDisableOrDeletePriceFeed: disableOrDeletePriceFeed,
      handleResetPriceFeed: resetPriceFeed,
      handleResetAllPriceFeeds: resetAllPriceFeeds,
      handleRestoreSavedPriceFeeds: restoreSavedPriceFeeds,
      handleSaveSharedPriceFeeds: saveSharedPriceFeeds,
      retryFailedBacktests,
    },
  };

  return <BacktestWorkspaceContext value={value}>{children}</BacktestWorkspaceContext>;
}
