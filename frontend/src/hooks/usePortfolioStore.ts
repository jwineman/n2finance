import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from 'react';
import { runBacktest } from '../api';
import type { TestRunConfig } from '../components/PortfolioBuilder';
import {
  DEFAULT_BENCHMARK_TICKER,
  encodeCustomPortfolioParam,
  isValidTickerSymbol,
  normalizeTickerSymbol,
  parseChartUrlState,
  type ChartUrlState,
  type UrlPortfolio,
} from '../lib/chartUrlState';
import {
  backtestKey,
  buildBenchmarksResponseFromSingleBacktest,
  collectUniqueBenchmarkTickers,
  dedupePortfolios,
  loadPortfoliosWithMigration,
  persistPortfolios,
  removeBacktest,
  removeBacktestsForPortfolio,
  removePortfolio,
  savePortfolioByAllocationKey,
  snapshotFromResponse,
  upsertBacktest,
  type Backtest,
  type BacktestSnapshot,
  type Portfolio,
} from '../lib/portfolioStore';
import {
  applyPriceFeedOverride,
  loadPriceFeedOverrides,
  persistPriceFeedOverrides,
  priceFeedOverridesSignature,
  removeOrDisablePriceFeed,
  resetPriceFeedToDefault,
  validatePriceFeedOverride,
} from '../lib/domain/priceFeed';
import { prepopulateStarterBacktests } from '../lib/starterBacktests';
import { rememberTickerDisplayLabelsFromCoverage } from '../lib/tickerSymbol';
import {
  compileBacktestToPortfolioSpec,
  computeBacktestSpecKey,
  formatBacktestLabel,
  importOrDedupePortfolio,
  importSharedPortfolioSpec,
  loadStrategiesWithMigration,
  normalizePortfolio,
  persistStrategies,
  portfolioKey,
  portfoliosUsingPortfolio,
  portfoliosUsingStrategy,
  removeStrategy,
  replacePortfolioInTree,
  strategyKey,
  upsertStrategy,
} from '../lib/strategyStore';
import type { BacktestResponse, BenchmarksResponse, PriceFeedRule, Strategy } from '../types';
import { DEFAULT_RISK_FREE_RATE_PCT } from '../utils';

export { DEFAULT_RISK_FREE_RATE_PCT };

function fetchSingleBenchmarkBacktest(
  ticker: string,
  priceFeedOverrides?: Readonly<Record<string, PriceFeedRule>>
): Promise<BacktestResponse> {
  const hasPriceFeeds = Boolean(priceFeedOverrides && Object.keys(priceFeedOverrides).length > 0);
  return runBacktest({
    portfolio: {
      name: ticker,
      slices: [{ kind: 'ticker', symbol: ticker, weight: 100 }],
      strategies: [],
    },
    initial_capital: 10000,
    risk_free_rate: { kind: 'historical' },
    align_to_benchmarks: false,
    include_benchmarks: false,
    start_date: null,
    end_date: null,
    ...(hasPriceFeeds ? { price_feeds: { ...priceFeedOverrides } } : {}),
  });
}

export const DEFAULT_BOGLE_PORTFOLIO: Portfolio = {
  name: 'Bogle 3-Fund',
  slices: [
    { kind: 'ticker', symbol: 'VTI', weight: 60 },
    { kind: 'ticker', symbol: 'VXUS', weight: 20 },
    { kind: 'ticker', symbol: 'BND', weight: 20 },
  ],
};

export interface PortfolioStoreState {
  portfolios: Portfolio[];
  backtests: Backtest[];
  strategies: Strategy[];
  /** Custom or modified price feed rules overriding built-in defaults. */
  priceFeedOverrides?: Record<string, PriceFeedRule>;
  /** True when `priceFeedOverrides` came from a shared URL and shouldn't overwrite localStorage until edited. */
  priceFeedsFromUrl?: boolean;
  /** Keys imported ephemerally from a shared URL; excluded from localStorage persistence until explicitly saved. */
  ephemeralPortfolioKeys?: readonly string[];
  /** Benchmark tickers parsed from the current URL snapshot (defaults to `[DEFAULT_BENCHMARK_TICKER]`). */
  fallbackBenchmarkTickers?: readonly string[];
}

export type PortfolioStoreAction =
  | {
      type: 'APPLY_PORTFOLIO_SAVE';
      portfolios: Portfolio[];
      saved: Portfolio;
      replacedKey: string | null;
    }
  | {
      type: 'DELETE_PORTFOLIO';
      targetKey: string;
    }
  | {
      type: 'UPSERT_BACKTEST';
      backtest: Backtest;
      portfolios?: Portfolio[];
    }
  | {
      type: 'REMOVE_BACKTEST';
      targetKey: string;
    }
  | {
      type: 'SAVE_STRATEGY';
      strategy: Strategy;
    }
  | {
      type: 'DELETE_STRATEGY';
      targetKey: string;
    }
  | {
      type: 'SET_PRICE_FEED_OVERRIDES';
      overrides: Record<string, PriceFeedRule>;
      persistToLocal?: boolean;
    }
  | {
      type: 'HYDRATE_FROM_URL';
      search: string;
    };

function dedupeBacktestsByKey(items: readonly Backtest[]): Backtest[] {
  const seen = new Set<string>();
  const out: Backtest[] = [];
  for (const bt of items) {
    const key = backtestKey(bt);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(bt);
  }
  return out;
}

/**
 * Pure immutable state transitions for portfolios, backtests, and strategies.
 * Cascading edits (renaming/modifying a nested child portfolio, editing/deleting a
 * strategy) propagate declaratively through every Portfolio tree and Backtest value.
 */
export function portfolioStoreReducer(
  state: PortfolioStoreState,
  action: PortfolioStoreAction
): PortfolioStoreState {
  switch (action.type) {
    case 'APPLY_PORTFOLIO_SAVE': {
      const savedKey = portfolioKey(action.saved);
      const replacedKey = action.replacedKey;
      const nextEphemeralPortfolioKeys = (state.ephemeralPortfolioKeys ?? []).filter(
        (k) => k !== savedKey && k !== replacedKey
      );
      const nextBacktests = replacedKey
        ? dedupeBacktestsByKey(
            state.backtests.map((bt) => {
              const nextPortfolio = replacePortfolioInTree(
                bt.portfolio,
                replacedKey,
                action.saved
              );
              return nextPortfolio === bt.portfolio ? bt : { ...bt, portfolio: nextPortfolio };
            })
          )
        : state.backtests;
      return {
        ...state,
        portfolios: action.portfolios,
        backtests: nextBacktests,
        ...(state.ephemeralPortfolioKeys !== undefined
          ? { ephemeralPortfolioKeys: nextEphemeralPortfolioKeys }
          : {}),
      };
    }

    case 'DELETE_PORTFOLIO': {
      if (portfoliosUsingPortfolio(state.portfolios, action.targetKey).length > 0) {
        return state;
      }
      return {
        ...state,
        portfolios: removePortfolio(state.portfolios, action.targetKey),
        backtests: removeBacktestsForPortfolio(state.backtests, action.targetKey),
        ...(state.ephemeralPortfolioKeys !== undefined
          ? {
              ephemeralPortfolioKeys: state.ephemeralPortfolioKeys.filter(
                (k) => k !== action.targetKey
              ),
            }
          : {}),
      };
    }

    case 'UPSERT_BACKTEST': {
      const nextBacktests = upsertBacktest(state.backtests, action.backtest).items;
      return {
        ...state,
        portfolios: action.portfolios ?? state.portfolios,
        backtests: nextBacktests,
      };
    }

    case 'REMOVE_BACKTEST': {
      return {
        ...state,
        backtests: removeBacktest(state.backtests, action.targetKey),
      };
    }

    case 'SAVE_STRATEGY': {
      const { items: nextStrategies } = upsertStrategy(state.strategies, action.strategy);
      return { ...state, strategies: nextStrategies };
    }

    case 'DELETE_STRATEGY': {
      if (portfoliosUsingStrategy(state.portfolios, action.targetKey).length > 0) {
        return state;
      }
      return {
        ...state,
        strategies: removeStrategy(state.strategies, action.targetKey),
      };
    }

    case 'SET_PRICE_FEED_OVERRIDES': {
      return {
        ...state,
        priceFeedOverrides: action.overrides,
        priceFeedsFromUrl: action.persistToLocal ? false : state.priceFeedsFromUrl,
      };
    }

    case 'HYDRATE_FROM_URL': {
      const currentEphemeralSet = new Set(state.ephemeralPortfolioKeys ?? []);
      const savedPortfolios = state.portfolios.filter(
        (p) => !currentEphemeralSet.has(portfolioKey(p))
      );
      const hydrated = hydrateStoreFromUrlSearch(savedPortfolios, state.strategies, action.search);
      const urlOverrides = hydrated.urlState.priceFeedOverrides;
      return {
        portfolios: hydrated.portfolios,
        backtests: hydrated.backtests,
        strategies: hydrated.strategies,
        ephemeralPortfolioKeys: hydrated.ephemeralPortfolioKeys,
        fallbackBenchmarkTickers: hydrated.fallbackBenchmarkTickers,
        priceFeedOverrides:
          urlOverrides !== null
            ? urlOverrides
            : state.priceFeedsFromUrl
              ? loadPriceFeedOverrides()
              : (state.priceFeedOverrides ?? {}),
        priceFeedsFromUrl: urlOverrides !== null,
      };
    }
  }
}

export const MAX_BACKTEST_CACHE_ENTRIES = 24;
export const MAX_BENCHMARK_CACHE_ENTRIES = 24;

function pruneRecordLru<V>(record: Record<string, V>, maxEntries: number): Record<string, V> {
  const keys = Object.keys(record);
  if (keys.length <= maxEntries) return record;
  const trimmed: Record<string, V> = {};
  for (const key of keys.slice(keys.length - maxEntries)) {
    trimmed[key] = record[key];
  }
  return trimmed;
}

export type BacktestFetchEntry =
  | { status: 'loading' }
  | { status: 'ready'; snapshot: BacktestSnapshot }
  | { status: 'error'; message: string };

export interface BacktestCacheError {
  readonly specKey: string;
  readonly label: string;
  readonly message: string;
}

export interface BacktestCacheState {
  bySpecKey: Record<string, BacktestFetchEntry>;
  fallbackByBacktestKey: Record<string, BacktestSnapshot>;
}

export type BacktestCacheAction =
  | { type: 'MARK_LOADING'; specKeys: readonly string[] }
  | {
      type: 'STORE_RESULTS';
      ready: ReadonlyArray<{ specKey: string; snapshot: BacktestSnapshot; btKeys: readonly string[] }>;
      failed: ReadonlyArray<{ specKey: string; message: string }>;
    }
  | { type: 'CLEAR_ERRORS'; specKeys?: readonly string[] }
  | { type: 'REKEY_FALLBACKS'; pairs: ReadonlyArray<readonly [string, string]> }
  | { type: 'DROP_FALLBACKS'; keys: readonly string[] };

const EMPTY_BACKTEST_CACHE: BacktestCacheState = {
  bySpecKey: {},
  fallbackByBacktestKey: {},
};

/**
 * Pure immutable cache state transitions for backtest snapshots and in-flight / failed fetch status.
 */
export function backtestCacheReducer(
  state: BacktestCacheState,
  action: BacktestCacheAction
): BacktestCacheState {
  switch (action.type) {
    case 'MARK_LOADING': {
      if (action.specKeys.length === 0) return state;
      const nextBySpecKey = { ...state.bySpecKey };
      for (const key of action.specKeys) {
        delete nextBySpecKey[key];
        nextBySpecKey[key] = { status: 'loading' };
      }
      return {
        ...state,
        bySpecKey: pruneRecordLru(nextBySpecKey, MAX_BACKTEST_CACHE_ENTRIES),
      };
    }

    case 'STORE_RESULTS': {
      if (action.ready.length === 0 && action.failed.length === 0) return state;
      const nextBySpecKey = { ...state.bySpecKey };
      const nextFallbacks = { ...state.fallbackByBacktestKey };
      for (const item of action.ready) {
        delete nextBySpecKey[item.specKey];
        nextBySpecKey[item.specKey] = { status: 'ready', snapshot: item.snapshot };
        for (const btKey of item.btKeys) {
          delete nextFallbacks[btKey];
          nextFallbacks[btKey] = item.snapshot;
        }
      }
      for (const item of action.failed) {
        delete nextBySpecKey[item.specKey];
        nextBySpecKey[item.specKey] = { status: 'error', message: item.message };
      }
      return {
        bySpecKey: pruneRecordLru(nextBySpecKey, MAX_BACKTEST_CACHE_ENTRIES),
        fallbackByBacktestKey: pruneRecordLru(nextFallbacks, MAX_BACKTEST_CACHE_ENTRIES),
      };
    }

    case 'CLEAR_ERRORS': {
      const targetSet = action.specKeys ? new Set(action.specKeys) : null;
      const nextBySpecKey = { ...state.bySpecKey };
      let changed = false;
      for (const [key, entry] of Object.entries(nextBySpecKey)) {
        if (entry.status === 'error' && (!targetSet || targetSet.has(key))) {
          delete nextBySpecKey[key];
          changed = true;
        }
      }
      return changed ? { ...state, bySpecKey: nextBySpecKey } : state;
    }

    case 'REKEY_FALLBACKS': {
      if (action.pairs.length === 0) return state;
      const nextFallbacks = { ...state.fallbackByBacktestKey };
      let changed = false;
      for (const [oldKey, newKey] of action.pairs) {
        if (state.fallbackByBacktestKey[oldKey]) {
          nextFallbacks[newKey] = state.fallbackByBacktestKey[oldKey];
          delete nextFallbacks[oldKey];
          changed = true;
        }
      }
      return changed ? { ...state, fallbackByBacktestKey: nextFallbacks } : state;
    }

    case 'DROP_FALLBACKS': {
      if (action.keys.length === 0) return state;
      const nextFallbacks = { ...state.fallbackByBacktestKey };
      let changed = false;
      for (const key of action.keys) {
        if (key in nextFallbacks) {
          delete nextFallbacks[key];
          changed = true;
        }
      }
      return changed ? { ...state, fallbackByBacktestKey: nextFallbacks } : state;
    }
  }
}

export interface HydratedUrlStoreData {
  urlState: ChartUrlState;
  portfolios: Portfolio[];
  backtests: Backtest[];
  strategies: Strategy[];
  priceFeedOverrides: Record<string, PriceFeedRule>;
  priceFeedsFromUrl: boolean;
  ephemeralPortfolioKeys: readonly string[];
  fallbackBenchmarkTickers: readonly string[];
  selectedPortfolioKey: string;
  initialSelectedStrategyKey: string | null;
  hidden: Record<string, boolean>;
  seededChanged: boolean;
}

export interface InitialStoreData extends Omit<HydratedUrlStoreData, 'seededChanged'> {
  shouldPersist: boolean;
}

function importSingleUrlPortfolio(
  state: PortfolioStoreState,
  hidden: Record<string, boolean>,
  urlPortfolio: UrlPortfolio,
  defaultBenchmarkTicker: string
): { state: PortfolioStoreState; hidden: Record<string, boolean>; importedBacktestKey: string } {
  let nextPortfolios = state.portfolios;
  let nextStrategies = state.strategies;
  let importedPortfolio: Portfolio;
  let overlayStrategies: Strategy[] = [];

  if (urlPortfolio.portfolio) {
    const imported = importSharedPortfolioSpec(
      urlPortfolio.portfolio,
      {
        ...(urlPortfolio.overlay_strategies !== undefined
          ? { overlay_strategies: urlPortfolio.overlay_strategies }
          : {}),
      },
      nextPortfolios,
      nextStrategies
    );
    nextPortfolios = imported.portfolios;
    nextStrategies = imported.strategies;
    importedPortfolio = imported.portfolio;
    overlayStrategies = imported.overlayStrategies;
  } else {
    const candidatePortfolio = normalizePortfolio({
      name: urlPortfolio.name,
      slices: urlPortfolio.allocations.map((a) => ({
        kind: 'ticker' as const,
        symbol: normalizeTickerSymbol(a.ticker),
        weight: a.weight,
      })),
    });
    const imported = importOrDedupePortfolio(nextPortfolios, candidatePortfolio);
    nextPortfolios = imported.items;
    importedPortfolio = imported.portfolio;
    if (urlPortfolio.overlay_strategies) {
      for (const overlay of urlPortfolio.overlay_strategies) {
        const res = upsertStrategy(nextStrategies, overlay);
        nextStrategies = res.items;
        overlayStrategies = [...overlayStrategies, res.saved];
      }
    }
  }

  // Migrate legacy URL drift threshold (`r: 3` with no rebalance strategy in `o`/`ns`)
  // into a first-class DriftBandRebalance strategy so `overlay_strategies` stays canonical.
  const allAttached = [...(importedPortfolio.strategies ?? []), ...overlayStrategies];
  const hasRebalanceStrategy = allAttached.some(
    (s) => s.kind === 'drift_band_rebalance' || s.kind === 'time_based_rebalance'
  );
  if (!hasRebalanceStrategy && urlPortfolio.rebalance_threshold_pct != null) {
    const res = upsertStrategy(nextStrategies, {
      kind: 'drift_band_rebalance',
      name: `Drift Band ±${urlPortfolio.rebalance_threshold_pct}%`,
      threshold_pct: urlPortfolio.rebalance_threshold_pct,
    });
    nextStrategies = res.items;
    overlayStrategies = [...overlayStrategies, res.saved];
  }

  const btRes = upsertBacktest(state.backtests, {
    portfolio: importedPortfolio,
    overlay_strategies: overlayStrategies,
    benchmark_ticker: urlPortfolio.benchmark_ticker ?? defaultBenchmarkTicker,
    initial_capital: urlPortfolio.initial_capital,
    risk_free_rate: urlPortfolio.risk_free_rate,
    align_to_benchmarks: urlPortfolio.align_to_benchmarks,
    start_date: urlPortfolio.start_date,
    end_date: urlPortfolio.end_date,
  });

  const importedBacktestKey = backtestKey(btRes.backtest);
  return {
    state: {
      portfolios: nextPortfolios,
      strategies: nextStrategies,
      backtests: btRes.items,
    },
    hidden: { ...hidden, [importedBacktestKey]: false },
    importedBacktestKey,
  };
}

export function hydrateStoreFromUrlSearch(
  savedPortfolios: Portfolio[],
  savedStrategies: Strategy[],
  urlSearch: string
): HydratedUrlStoreData {
  const urlState = parseChartUrlState(urlSearch);
  const baseState: PortfolioStoreState = {
    portfolios: savedPortfolios,
    strategies: savedStrategies,
    backtests: [],
  };

  const seeded = !urlState.hasSeriesParam
    ? (() => {
        const res = prepopulateStarterBacktests(
          baseState.portfolios,
          baseState.strategies,
          baseState.backtests
        );
        const visibleStarterEntries = Object.fromEntries(
          res.backtests.map((bt) => [backtestKey(bt), false])
        );
        return {
          state: res,
          hidden: { ...urlState.hidden, ...visibleStarterEntries },
          selectedBacktestKey: res.selectedBacktestKey,
          changed: true,
        };
      })()
    : {
        state: baseState,
        hidden: { ...urlState.hidden },
        selectedBacktestKey: null,
        changed: false,
      };

  const urlTokens = urlState.portfolios.map((item) => encodeCustomPortfolioParam(item));
  const seenTokens = new Set<string>();
  const uniqueUrlItems = urlState.portfolios
    .map((item, idx) => ({ item, token: urlTokens[idx] }))
    .filter(({ token }) => {
      if (seenTokens.has(token)) return false;
      seenTokens.add(token);
      return true;
    });

  // Decode URL-shared portfolios & strategies into an isolated ephemeral buffer so opening or
  // navigating to a shared link never truncates or overwrites the user's saved localStorage library.
  const tokenToBacktestKey = new Map<string, string>();
  const defaultUrlBenchmark = urlState.benchmarkTicker ?? DEFAULT_BENCHMARK_TICKER;
  const urlImported = uniqueUrlItems.reduce(
    (acc, { item, token }) => {
      const next = importSingleUrlPortfolio(acc.state, acc.hidden, item, defaultUrlBenchmark);
      tokenToBacktestKey.set(token, next.importedBacktestKey);
      return { state: next.state, hidden: next.hidden };
    },
    {
      state: {
        portfolios: [] as Portfolio[],
        strategies: [] as Strategy[],
        backtests: seeded.state.backtests,
      },
      hidden: seeded.hidden,
    }
  );

  const initialSelectedStrategyKey: string | null = (() => {
    const sel = urlState.selectedSeries;
    if (!sel) return seeded.selectedBacktestKey;
    if (sel.kind === 'benchmark') {
      return urlImported.hidden[sel.ticker] ? null : sel.ticker;
    }
    const token = urlTokens[sel.index];
    return token ? (tokenToBacktestKey.get(token) ?? null) : null;
  })();

  const savedPortfolioKeySet = new Set(seeded.state.portfolios.map(portfolioKey));
  const ephemeralPortfolios = urlImported.state.portfolios.filter(
    (p) => !savedPortfolioKeySet.has(portfolioKey(p))
  );
  const mergedPortfolios = [...seeded.state.portfolios, ...ephemeralPortfolios];
  const fallbackBenchmarkTickers =
    urlState.benchmarkTickers.length > 0 ? urlState.benchmarkTickers : [DEFAULT_BENCHMARK_TICKER];

  const localPriceFeedOverrides = loadPriceFeedOverrides();
  const priceFeedsFromUrl = urlState.priceFeedOverrides !== null;
  const initialPriceFeedOverrides = urlState.priceFeedOverrides ?? localPriceFeedOverrides;

  // URL-loaded backtests retain their embedded portfolio & overlay strategies as immutable values,
  // without recreating strategies the user did not create (or previously deleted) in Saved Strategies.
  return {
    urlState,
    portfolios: mergedPortfolios,
    backtests: urlImported.state.backtests,
    strategies: seeded.state.strategies,
    priceFeedOverrides: initialPriceFeedOverrides,
    priceFeedsFromUrl,
    ephemeralPortfolioKeys: ephemeralPortfolios.map(portfolioKey),
    fallbackBenchmarkTickers,
    selectedPortfolioKey: portfolioKey(mergedPortfolios[0] ?? DEFAULT_BOGLE_PORTFOLIO),
    initialSelectedStrategyKey,
    hidden: urlImported.hidden,
    seededChanged: seeded.changed,
  };
}

function computeInitialStoreData(): InitialStoreData {
  const {
    strategies: localStrategies,
    legacyById: legacyStrategiesById,
    changed: strategiesChanged,
  } = loadStrategiesWithMigration();

  // Migrate any legacy ID-based portfolios into immutable Portfolio trees and dedupe by content key.
  const { portfolios: loadedPortfolios, migrated: portfoliosMigrated } =
    loadPortfoliosWithMigration(undefined, legacyStrategiesById);
  const { portfolios: localPortfolios, changed: portfoliosDeduped } =
    dedupePortfolios(loadedPortfolios);

  const { seededChanged, ...hydrated } = hydrateStoreFromUrlSearch(
    localPortfolios,
    localStrategies,
    window.location.search
  );

  return {
    ...hydrated,
    shouldPersist:
      strategiesChanged || portfoliosMigrated || portfoliosDeduped || seededChanged,
  };
}

export function usePortfolioStore() {
  const initialStore = useMemo(() => computeInitialStoreData(), []);

  const [benchmarkCacheByTicker, setBenchmarkCacheByTicker] = useState<
    Record<string, BenchmarksResponse>
  >({});
  const benchmarkCacheRef = useRef(benchmarkCacheByTicker);
  benchmarkCacheRef.current = benchmarkCacheByTicker;
  const inFlightBenchmarksRef = useRef<Set<string>>(new Set());

  const [storeState, dispatch] = useReducer(portfolioStoreReducer, initialStore, (boot) => ({
    portfolios: boot.portfolios,
    backtests: boot.backtests,
    strategies: boot.strategies,
    priceFeedOverrides: boot.priceFeedOverrides,
    priceFeedsFromUrl: boot.priceFeedsFromUrl,
    ephemeralPortfolioKeys: boot.ephemeralPortfolioKeys,
    fallbackBenchmarkTickers: boot.fallbackBenchmarkTickers,
  }));
  const storeStateRef = useRef(storeState);
  storeStateRef.current = storeState;
  const { portfolios, backtests, strategies } = storeState;
  const priceFeedOverrides = useMemo(
    () => storeState.priceFeedOverrides ?? {},
    [storeState.priceFeedOverrides]
  );
  const priceFeedsFromUrl = storeState.priceFeedsFromUrl ?? false;
  const priceFeedsSig = useMemo(
    () => priceFeedOverridesSignature(priceFeedOverrides),
    [priceFeedOverrides]
  );
  const ephemeralPortfolioKeys = useMemo(
    () => storeState.ephemeralPortfolioKeys ?? [],
    [storeState.ephemeralPortfolioKeys]
  );
  const fallbackBenchmarkTickers = useMemo(
    () => storeState.fallbackBenchmarkTickers ?? [DEFAULT_BENCHMARK_TICKER],
    [storeState.fallbackBenchmarkTickers]
  );

  // Invalidate cached benchmark responses whenever custom price feed overrides change.
  const prevPriceFeedsSigRef = useRef(priceFeedsSig);
  useEffect(() => {
    if (prevPriceFeedsSigRef.current === priceFeedsSig) return;
    prevPriceFeedsSigRef.current = priceFeedsSig;
    benchmarkCacheRef.current = {};
    inFlightBenchmarksRef.current.clear();
    setBenchmarkCacheByTicker({});
  }, [priceFeedsSig]);

  const requiredBenchmarkTickers = useMemo(
    () => collectUniqueBenchmarkTickers(backtests, fallbackBenchmarkTickers),
    [backtests, fallbackBenchmarkTickers]
  );
  const benchmarkTicker = requiredBenchmarkTickers[0] ?? DEFAULT_BENCHMARK_TICKER;

  const [backtestCache, dispatchCache] = useReducer(backtestCacheReducer, EMPTY_BACKTEST_CACHE);
  const [loadingBenchmarks, setLoadingBenchmarks] = useState(true);
  const [loadingBacktest, setLoadingBacktest] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const isMountedRef = useRef(true);
  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
    };
  }, []);

  // Single persistence boundary: sync only user-saved portfolios & strategies to localStorage
  // (ephemeral URL-shared portfolios are excluded until explicitly saved/edited by the user,
  // and popstate URL swaps that leave saved data untouched skip localStorage writes).
  const lastPersistedSignatureRef = useRef<string | null>(null);
  useEffect(() => {
    const ephemeralPortfolioSet = new Set(ephemeralPortfolioKeys);
    const persistablePortfolios = portfolios.filter(
      (p) => !ephemeralPortfolioSet.has(portfolioKey(p))
    );
    const signature = JSON.stringify({
      portfolios: persistablePortfolios,
      strategies,
      ...(priceFeedsFromUrl ? {} : { priceFeedOverrides }),
    });

    if (lastPersistedSignatureRef.current === null) {
      lastPersistedSignatureRef.current = signature;
      if (!initialStore.shouldPersist) return;
      persistPortfolios(persistablePortfolios);
      persistStrategies(strategies);
      if (!priceFeedsFromUrl) {
        persistPriceFeedOverrides(priceFeedOverrides);
      }
      return;
    }
    if (signature === lastPersistedSignatureRef.current) return;
    lastPersistedSignatureRef.current = signature;
    persistPortfolios(persistablePortfolios);
    persistStrategies(strategies);
    if (!priceFeedsFromUrl) {
      persistPriceFeedOverrides(priceFeedOverrides);
    }
  }, [
    portfolios,
    strategies,
    priceFeedOverrides,
    priceFeedsFromUrl,
    ephemeralPortfolioKeys,
    initialStore,
  ]);

  // Load any uncached required benchmark tickers via POST /api/backtest (bounded concurrency 2).
  useEffect(() => {
    const missing = requiredBenchmarkTickers.filter(
      (ticker) =>
        !benchmarkCacheRef.current[ticker] && !inFlightBenchmarksRef.current.has(ticker)
    );
    if (missing.length === 0) {
      if (inFlightBenchmarksRef.current.size === 0) {
        setLoadingBenchmarks(false);
      }
      return;
    }

    for (const ticker of missing) {
      inFlightBenchmarksRef.current.add(ticker);
    }
    setLoadingBenchmarks(true);
    setError(null);

    const MAX_CONCURRENCY = 2;
    void (async () => {
      try {
        for (let i = 0; i < missing.length; i += MAX_CONCURRENCY) {
          const batch = missing.slice(i, i + MAX_CONCURRENCY);
          const settled = await Promise.allSettled(
            batch.map(async (ticker) => {
              const resp = await fetchSingleBenchmarkBacktest(ticker, priceFeedOverrides);
              rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage);
              return { ticker, built: buildBenchmarksResponseFromSingleBacktest(ticker, resp) };
            })
          );

          const readyEntries: Array<{ ticker: string; built: BenchmarksResponse }> = [];
          let firstError: string | null = null;
          for (let j = 0; j < settled.length; j += 1) {
            const ticker = batch[j];
            const outcome = settled[j];
            inFlightBenchmarksRef.current.delete(ticker);
            if (outcome.status === 'fulfilled') {
              readyEntries.push(outcome.value);
            } else if (!firstError) {
              firstError =
                outcome.reason instanceof Error
                  ? outcome.reason.message
                  : `Failed to load benchmark ticker ${ticker}`;
            }
          }

          if (isMountedRef.current) {
            if (readyEntries.length > 0) {
              const nextCache = { ...benchmarkCacheRef.current };
              for (const entry of readyEntries) {
                delete nextCache[entry.ticker];
                nextCache[entry.ticker] = entry.built;
              }
              const prunedCache = pruneRecordLru(nextCache, MAX_BENCHMARK_CACHE_ENTRIES);
              benchmarkCacheRef.current = prunedCache;
              setBenchmarkCacheByTicker((prev) => {
                const updated = { ...prev };
                for (const entry of readyEntries) {
                  delete updated[entry.ticker];
                  updated[entry.ticker] = entry.built;
                }
                return pruneRecordLru(updated, MAX_BENCHMARK_CACHE_ENTRIES);
              });
            }
            if (firstError) {
              setError(firstError);
            }
          }
        }
      } finally {
        for (const ticker of missing) {
          inFlightBenchmarksRef.current.delete(ticker);
        }
        if (isMountedRef.current && inFlightBenchmarksRef.current.size === 0) {
          setLoadingBenchmarks(false);
        }
      }
    })();
  }, [requiredBenchmarkTickers, priceFeedOverrides, priceFeedsSig]);

  // Home picker always offers at least the default Bogle 3-Fund preset when no portfolios are saved yet
  const pickerPortfolios = useMemo(
    () => (portfolios.length > 0 ? portfolios : [DEFAULT_BOGLE_PORTFOLIO]),
    [portfolios]
  );

  // Derive each active backtest's compiled Portfolio spec and canonical cache key during render.
  // Any edit to a portfolio, nested child sleeve, attached strategy, or price feed changes `specKey`
  // automatically, triggering the reactive cache effect below with zero manual invalidation.
  const compiledBacktestTargets = useMemo(
    () =>
      backtests.map((bt) => {
        const btKey = backtestKey(bt);
        const portfolioSpec = compileBacktestToPortfolioSpec(bt);
        const specKey = computeBacktestSpecKey(portfolioSpec, {
          initial_capital: bt.initial_capital,
          risk_free_rate: bt.risk_free_rate,
          price_feeds: priceFeedOverrides,
        });
        const displayName = formatBacktestLabel(bt);
        return { bt, btKey, portfolioSpec, specKey, displayName };
      }),
    [backtests, priceFeedOverrides]
  );

  // Project spec-keyed cache entries onto backtest content keys (falling back to the last snapshot
  // while a modified spec is recalculating so curves never flicker out).
  const snapshots = useMemo(() => {
    const out: Record<string, BacktestSnapshot> = {};
    for (const target of compiledBacktestTargets) {
      const entry = backtestCache.bySpecKey[target.specKey];
      const snap =
        entry?.status === 'ready'
          ? entry.snapshot
          : backtestCache.fallbackByBacktestKey[target.btKey];
      if (snap) {
        out[target.btKey] = snap;
      }
    }
    return out;
  }, [compiledBacktestTargets, backtestCache]);

  const backtestErrors = useMemo<readonly BacktestCacheError[]>(() => {
    const out: BacktestCacheError[] = [];
    const seen = new Set<string>();
    for (const target of compiledBacktestTargets) {
      if (seen.has(target.specKey)) continue;
      const entry = backtestCache.bySpecKey[target.specKey];
      if (entry?.status === 'error') {
        seen.add(target.specKey);
        out.push({
          specKey: target.specKey,
          label: target.displayName,
          message: entry.message,
        });
      }
    }
    return out;
  }, [compiledBacktestTargets, backtestCache.bySpecKey]);

  const retryFailedBacktests = useCallback((specKeys?: readonly string[]) => {
    setError(null);
    dispatchCache({ type: 'CLEAR_ERRORS', ...(specKeys ? { specKeys } : {}) });
  }, []);
  // bounded concurrency (2) and `include_benchmarks: false`.
  useEffect(() => {
    const missingByKey = new Map<string, (typeof compiledBacktestTargets)[number]>();
    const btKeysBySpecKey = new Map<string, string[]>();
    for (const target of compiledBacktestTargets) {
      const keys = btKeysBySpecKey.get(target.specKey) ?? [];
      keys.push(target.btKey);
      btKeysBySpecKey.set(target.specKey, keys);

      if (!backtestCache.bySpecKey[target.specKey] && !missingByKey.has(target.specKey)) {
        missingByKey.set(target.specKey, target);
      }
    }

    const toFetch = Array.from(missingByKey.values());
    if (toFetch.length === 0) return;

    dispatchCache({ type: 'MARK_LOADING', specKeys: toFetch.map((item) => item.specKey) });

    const MAX_CONCURRENCY = 2;
    void (async () => {
      for (let i = 0; i < toFetch.length; i += MAX_CONCURRENCY) {
        const batch = toFetch.slice(i, i + MAX_CONCURRENCY);
        const settled = await Promise.allSettled(
          batch.map(async (item) => {
            const hasPriceFeeds = Object.keys(priceFeedOverrides).length > 0;
            const resp = await runBacktest({
              portfolio: item.portfolioSpec,
              initial_capital: item.bt.initial_capital,
              risk_free_rate: item.bt.risk_free_rate,
              align_to_benchmarks: false,
              include_benchmarks: false,
              start_date: null,
              end_date: null,
              ...(hasPriceFeeds ? { price_feeds: { ...priceFeedOverrides } } : {}),
            });
            rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage);
            return {
              specKey: item.specKey,
              snapshot: snapshotFromResponse(resp, item.displayName),
            };
          })
        );

        const ready: Array<{
          specKey: string;
          snapshot: BacktestSnapshot;
          btKeys: readonly string[];
        }> = [];
        const failed: Array<{ specKey: string; message: string }> = [];
        for (let j = 0; j < settled.length; j += 1) {
          const item = batch[j];
          const outcome = settled[j];
          if (outcome.status === 'fulfilled') {
            ready.push({
              specKey: outcome.value.specKey,
              snapshot: outcome.value.snapshot,
              btKeys: btKeysBySpecKey.get(item.specKey) ?? [],
            });
          } else {
            failed.push({
              specKey: item.specKey,
              message:
                outcome.reason instanceof Error
                  ? outcome.reason.message
                  : 'Backtest failed unexpectedly',
            });
          }
        }

        if (isMountedRef.current && (ready.length > 0 || failed.length > 0)) {
          dispatchCache({ type: 'STORE_RESULTS', ready, failed });
        }
      }
    })();
  }, [compiledBacktestTargets, backtestCache.bySpecKey, priceFeedOverrides]);

  const runUserBacktest = useCallback(
    async (
      cfg: TestRunConfig
    ): Promise<{
      backtestKey: string;
      portfolioKey: string;
      benchmarkTicker: string;
    } | null> => {
      const rawBenchmark = (cfg.benchmarkTicker ?? '').trim();
      if (!isValidTickerSymbol(rawBenchmark)) {
        setError('A valid benchmark ticker (e.g. VT, SPY, or base:0x...) is required.');
        return null;
      }
      const cleanBenchmark = normalizeTickerSymbol(rawBenchmark);

      setLoadingBacktest(true);
      setError(null);
      try {
        let chosenBase =
          portfolios.find((p) => portfolioKey(p) === cfg.selectedPortfolioKey) ??
          portfolios[0] ??
          DEFAULT_BOGLE_PORTFOLIO;

        let nextPortfolios: Portfolio[] | undefined;
        // If running the fallback default preset before any portfolio is stored, save it first
        if (!portfolios.some((p) => portfolioKey(p) === portfolioKey(chosenBase))) {
          const savedDefault = savePortfolioByAllocationKey(portfolios, chosenBase);
          if (savedDefault.ok) {
            nextPortfolios = savedDefault.items;
            chosenBase = savedDefault.saved;
          }
        }

        const nativeKeySet = new Set((chosenBase.strategies ?? []).map(strategyKey));
        const overlayStrategies = cfg.strategies.filter(
          (strat) => !nativeKeySet.has(strategyKey(strat))
        );

        const initialCapital =
          parseFloat(cfg.initialCapital.replace(/[$,\s]/g, '')) || 10000;
        const riskFreeRate = cfg.riskFreeRate;

        const testedBacktest: Backtest = {
          portfolio: chosenBase,
          overlay_strategies: overlayStrategies,
          benchmark_ticker: cleanBenchmark,
          initial_capital: initialCapital,
          risk_free_rate: riskFreeRate,
          align_to_benchmarks: cfg.alignToBenchmarks,
          start_date: null,
          end_date: null,
        };
        const testedBtKey = backtestKey(testedBacktest);

        const portfolioSpec = compileBacktestToPortfolioSpec(testedBacktest);
        const specKey = computeBacktestSpecKey(portfolioSpec, {
          initial_capital: initialCapital,
          risk_free_rate: riskFreeRate,
          price_feeds: priceFeedOverrides,
        });

        const needsBenchmarkFetch =
          !benchmarkCacheRef.current[cleanBenchmark] &&
          !inFlightBenchmarksRef.current.has(cleanBenchmark);

        // Claim `cleanBenchmark` before awaiting so any concurrent effect doesn't duplicate the fetch.
        // Dispatch `UPSERT_BACKTEST` atomically after both requests succeed so the chart never
        // unmounts/flashes mid-request or retains a half-loaded backtest on error.
        if (needsBenchmarkFetch) {
          inFlightBenchmarksRef.current.add(cleanBenchmark);
        }

        const hasPriceFeeds = Object.keys(priceFeedOverrides).length > 0;
        let resp;
        let benchResp = null;
        try {
          const [btOut, bmOut] = await Promise.all([
            runBacktest({
              portfolio: portfolioSpec,
              initial_capital: initialCapital,
              risk_free_rate: riskFreeRate,
              align_to_benchmarks: false,
              include_benchmarks: false,
              start_date: null,
              end_date: null,
              ...(hasPriceFeeds ? { price_feeds: { ...priceFeedOverrides } } : {}),
            }),
            needsBenchmarkFetch
              ? fetchSingleBenchmarkBacktest(cleanBenchmark, priceFeedOverrides)
              : Promise.resolve(null),
          ]);
          resp = btOut;
          benchResp = bmOut;
        } catch (runErr) {
          if (needsBenchmarkFetch) {
            inFlightBenchmarksRef.current.delete(cleanBenchmark);
          }
          const message =
            runErr instanceof Error ? runErr.message : 'Backtest failed unexpectedly';
          dispatchCache({
            type: 'STORE_RESULTS',
            ready: [],
            failed: [{ specKey, message }],
          });
          throw runErr;
        }

        if (needsBenchmarkFetch) {
          inFlightBenchmarksRef.current.delete(cleanBenchmark);
        }

        const displayName = formatBacktestLabel(testedBacktest);
        rememberTickerDisplayLabelsFromCoverage(resp.ticker_coverage);
        const snap = snapshotFromResponse(resp, displayName);
        if (benchResp) {
          rememberTickerDisplayLabelsFromCoverage(benchResp.ticker_coverage);
          const built = buildBenchmarksResponseFromSingleBacktest(cleanBenchmark, benchResp);
          const nextBenchCache = pruneRecordLru(
            { ...benchmarkCacheRef.current, [cleanBenchmark]: built },
            MAX_BENCHMARK_CACHE_ENTRIES
          );
          benchmarkCacheRef.current = nextBenchCache;
          setBenchmarkCacheByTicker((prev) =>
            pruneRecordLru({ ...prev, [cleanBenchmark]: built }, MAX_BENCHMARK_CACHE_ENTRIES)
          );
        }
        dispatchCache({
          type: 'STORE_RESULTS',
          ready: [{ specKey, snapshot: snap, btKeys: [testedBtKey] }],
          failed: [],
        });
        dispatch({
          type: 'UPSERT_BACKTEST',
          backtest: testedBacktest,
          ...(nextPortfolios ? { portfolios: nextPortfolios } : {}),
        });

        return {
          backtestKey: testedBtKey,
          portfolioKey: portfolioKey(chosenBase),
          benchmarkTicker: cleanBenchmark,
        };
      } catch (err) {
        setError(err instanceof Error ? err.message : 'Backtest failed unexpectedly');
        return null;
      } finally {
        setLoadingBacktest(false);
      }
    },
    [portfolios, priceFeedOverrides]
  );

  const saveBasePortfolio = useCallback(
    (
      draft: Portfolio,
      editingKey?: string | null
    ):
      | { ok: true; savedKey: string; rekeyedBacktests: Array<[string, string]> }
      | { ok: false; error: string } => {
      const ephemeralSet = new Set(ephemeralPortfolioKeys);
      const savedOnlyPortfolios = portfolios.filter(
        (p) => !ephemeralSet.has(portfolioKey(p)) || portfolioKey(p) === editingKey
      );
      const outcome = savePortfolioByAllocationKey(savedOnlyPortfolios, draft, editingKey);
      if (!outcome.ok) {
        return { ok: false, error: outcome.error };
      }

      const savedKeySet = new Set(outcome.items.map(portfolioKey));
      const remainingEphemeral = portfolios.filter((p) => {
        const key = portfolioKey(p);
        return ephemeralSet.has(key) && key !== editingKey && !savedKeySet.has(key);
      });
      const mergedItems = [...outcome.items, ...remainingEphemeral];

      const rekeyedBacktests: Array<[string, string]> = [];
      if (outcome.replacedKey) {
        for (const bt of backtests) {
          const nextPortfolio = replacePortfolioInTree(
            bt.portfolio,
            outcome.replacedKey,
            outcome.saved
          );
          if (nextPortfolio !== bt.portfolio) {
            const oldKey = backtestKey(bt);
            const newKey = backtestKey({ ...bt, portfolio: nextPortfolio });
            if (oldKey !== newKey) {
              rekeyedBacktests.push([oldKey, newKey]);
            }
          }
        }
      }

      if (rekeyedBacktests.length > 0) {
        dispatchCache({ type: 'REKEY_FALLBACKS', pairs: rekeyedBacktests });
      }

      dispatch({
        type: 'APPLY_PORTFOLIO_SAVE',
        portfolios: mergedItems,
        saved: outcome.saved,
        replacedKey: outcome.replacedKey,
      });
      return { ok: true, savedKey: portfolioKey(outcome.saved), rekeyedBacktests };
    },
    [portfolios, backtests, ephemeralPortfolioKeys]
  );

  const deleteBasePortfolio = useCallback(
    (target: Portfolio): { removedBacktestKeys: Set<string>; fallbackPortfolioKey: string } => {
      const targetKey = portfolioKey(target);
      if (portfoliosUsingPortfolio(portfolios, targetKey).length > 0) {
        return {
          removedBacktestKeys: new Set(),
          fallbackPortfolioKey: portfolioKey(portfolios[0] ?? DEFAULT_BOGLE_PORTFOLIO),
        };
      }
      const nextPortfolios = removePortfolio(portfolios, targetKey);
      const removedBacktestKeys = new Set(
        backtests
          .filter((bt) => portfolioKey(bt.portfolio) === targetKey)
          .map((bt) => backtestKey(bt))
      );

      dispatch({ type: 'DELETE_PORTFOLIO', targetKey });

      if (removedBacktestKeys.size > 0) {
        dispatchCache({ type: 'DROP_FALLBACKS', keys: Array.from(removedBacktestKeys) });
      }

      return {
        removedBacktestKeys,
        fallbackPortfolioKey: portfolioKey(nextPortfolios[0] ?? DEFAULT_BOGLE_PORTFOLIO),
      };
    },
    [portfolios, backtests]
  );

  const removeActiveBacktest = useCallback((targetKey: string) => {
    dispatch({ type: 'REMOVE_BACKTEST', targetKey });
    dispatchCache({ type: 'DROP_FALLBACKS', keys: [targetKey] });
  }, []);

  const saveStrategy = useCallback(
    (strategy: Strategy): { saved: Strategy; isNew: boolean } => {
      const prevKeys = new Set(strategies.map(strategyKey));
      const { saved } = upsertStrategy(strategies, strategy);
      dispatch({ type: 'SAVE_STRATEGY', strategy });
      return { saved, isNew: !prevKeys.has(strategyKey(saved)) };
    },
    [strategies]
  );

  const deleteStrategy = useCallback(
    (targetKey: string): boolean => {
      if (portfoliosUsingStrategy(portfolios, targetKey).length > 0) {
        return false;
      }
      dispatch({ type: 'DELETE_STRATEGY', targetKey });
      return true;
    },
    [portfolios]
  );

  const savePriceFeed = useCallback(
    (
      targetSymbol: string,
      rule: PriceFeedRule,
      editingTarget?: string | null
    ): { ok: true } | { ok: false; error: string } => {
      const baseOverrides =
        editingTarget && normalizeTickerSymbol(editingTarget) !== normalizeTickerSymbol(targetSymbol)
          ? removeOrDisablePriceFeed(priceFeedOverrides, editingTarget)
          : priceFeedOverrides;
      const validation = validatePriceFeedOverride(baseOverrides, targetSymbol, rule);
      if (!validation.ok) {
        return { ok: false, error: validation.error };
      }
      const next = applyPriceFeedOverride(
        baseOverrides,
        validation.normalizedTarget,
        validation.normalizedRule
      );
      dispatch({ type: 'SET_PRICE_FEED_OVERRIDES', overrides: next });
      return { ok: true };
    },
    [priceFeedOverrides]
  );

  const disableOrDeletePriceFeed = useCallback(
    (targetSymbol: string) => {
      const next = removeOrDisablePriceFeed(priceFeedOverrides, targetSymbol);
      dispatch({ type: 'SET_PRICE_FEED_OVERRIDES', overrides: next });
    },
    [priceFeedOverrides]
  );

  const resetPriceFeed = useCallback(
    (targetSymbol: string) => {
      const next = resetPriceFeedToDefault(priceFeedOverrides, targetSymbol);
      dispatch({ type: 'SET_PRICE_FEED_OVERRIDES', overrides: next });
    },
    [priceFeedOverrides]
  );

  const resetAllPriceFeeds = useCallback(() => {
    dispatch({ type: 'SET_PRICE_FEED_OVERRIDES', overrides: {} });
  }, []);

  const restoreSavedPriceFeeds = useCallback(() => {
    dispatch({
      type: 'SET_PRICE_FEED_OVERRIDES',
      overrides: loadPriceFeedOverrides(),
      persistToLocal: true,
    });
  }, []);

  const saveSharedPriceFeeds = useCallback(() => {
    dispatch({
      type: 'SET_PRICE_FEED_OVERRIDES',
      overrides: priceFeedOverrides,
      persistToLocal: true,
    });
  }, [priceFeedOverrides]);

  const hydrateFromUrlSearch = useCallback((search: string): HydratedUrlStoreData => {
    const current = storeStateRef.current;
    const currentEphemeralSet = new Set(current.ephemeralPortfolioKeys ?? []);
    const savedPortfolios = current.portfolios.filter(
      (p) => !currentEphemeralSet.has(portfolioKey(p))
    );
    const hydrated = hydrateStoreFromUrlSearch(savedPortfolios, current.strategies, search);
    dispatch({ type: 'HYDRATE_FROM_URL', search });
    return hydrated;
  }, []);

  return {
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
    loading: loadingBenchmarks || loadingBacktest,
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
  };
}
