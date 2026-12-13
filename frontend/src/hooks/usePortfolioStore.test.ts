import { describe, expect, it } from 'vitest';
import { buildChartSearchParams } from '../lib/chartUrlState';
import {
  backtestKey,
  savePortfolioByAllocationKey,
} from '../lib/portfolioStore';
import {
  computePortfolioLeafAllocations,
  portfolioKey,
  strategyKey,
} from '../lib/strategyStore';
import {
  makeBacktest,
  makePortfolio,
  STRAT_DCA_WEEKLY_100,
  STRAT_DRIFT_3,
  STRAT_TREND_21_126_WEEKLY,
} from '../test/fixtures';
import type { Portfolio } from '../types';
import {
  backtestCacheReducer,
  MAX_BACKTEST_CACHE_ENTRIES,
  portfolioStoreReducer,
  type BacktestCacheState,
  type PortfolioStoreState,
} from './usePortfolioStore';

describe('portfolioStoreReducer', () => {
  it('cascades nested child portfolio edits into parent portfolios and active backtests without mutating prior state', () => {
    const childV1 = makePortfolio('Trend Sleeve', [
      ['SPY', 60],
      ['GLD', 40],
    ]);
    const parentV1: Portfolio = {
      name: '80/20 Blend',
      slices: [
        { kind: 'ticker', symbol: 'VTI', weight: 80 },
        { kind: 'portfolio', portfolio: childV1, weight: 20 },
      ],
    };
    const state: PortfolioStoreState = {
      portfolios: [childV1, parentV1],
      backtests: [makeBacktest({ portfolio: parentV1, overlay_strategies: [STRAT_DRIFT_3] })],
      strategies: [STRAT_DRIFT_3],
    };

    const childV2 = makePortfolio('Trend Sleeve', [
      ['SPY', 50],
      ['GLD', 50],
    ]);
    const saveOutcome = savePortfolioByAllocationKey(
      state.portfolios,
      childV2,
      portfolioKey(childV1)
    );
    expect(saveOutcome.ok).toBe(true);
    if (!saveOutcome.ok) return;

    const next = portfolioStoreReducer(state, {
      type: 'APPLY_PORTFOLIO_SAVE',
      portfolios: saveOutcome.items,
      saved: saveOutcome.saved,
      replacedKey: saveOutcome.replacedKey,
    });

    // Prior state stays strictly untouched (immutable value semantics)
    expect(computePortfolioLeafAllocations(state.backtests[0].portfolio)).toEqual([
      { ticker: 'VTI', weight: 80 },
      { ticker: 'SPY', weight: 12 },
      { ticker: 'GLD', weight: 8 },
    ]);

    // Both saved parent portfolio and active backtest reflect the edited 50/50 child sleeve
    expect(computePortfolioLeafAllocations(next.portfolios[1])).toEqual([
      { ticker: 'VTI', weight: 80 },
      { ticker: 'GLD', weight: 10 },
      { ticker: 'SPY', weight: 10 },
    ]);
    expect(computePortfolioLeafAllocations(next.backtests[0].portfolio)).toEqual([
      { ticker: 'VTI', weight: 80 },
      { ticker: 'GLD', weight: 10 },
      { ticker: 'SPY', weight: 10 },
    ]);
  });

  it('prevents deleting a portfolio while it is nested inside another portfolio, and allows deleting standalone portfolios', () => {
    const child = makePortfolio('Child Sleeve', [['SPY', 100]]);
    const parent: Portfolio = {
      name: 'Parent Blend',
      slices: [
        { kind: 'portfolio', portfolio: child, weight: 60 },
        { kind: 'ticker', symbol: 'BND', weight: 40 },
      ],
    };
    const state: PortfolioStoreState = {
      portfolios: [child, parent],
      backtests: [
        makeBacktest({ portfolio: child, overlay_strategies: [] }),
        makeBacktest({ portfolio: parent, overlay_strategies: [] }),
      ],
      strategies: [],
    };

    // Deleting Child Sleeve while nested in Parent Blend is blocked
    const blocked = portfolioStoreReducer(state, {
      type: 'DELETE_PORTFOLIO',
      targetKey: portfolioKey(child),
    });
    expect(blocked).toBe(state);

    // Deleting Parent Blend succeeds (nothing nests it) and removes only its backtest
    const afterParentDelete = portfolioStoreReducer(state, {
      type: 'DELETE_PORTFOLIO',
      targetKey: portfolioKey(parent),
    });
    expect(afterParentDelete.portfolios.map((p) => p.name)).toEqual(['Child Sleeve']);
    expect(afterParentDelete.backtests.map((b) => b.portfolio.name)).toEqual(['Child Sleeve']);

    // Now Child Sleeve is no longer nested and can be deleted
    const afterChildDelete = portfolioStoreReducer(afterParentDelete, {
      type: 'DELETE_PORTFOLIO',
      targetKey: portfolioKey(child),
    });
    expect(afterChildDelete.portfolios).toEqual([]);
    expect(afterChildDelete.backtests).toEqual([]);
  });

  it('prevents deleting a strategy while any portfolio uses it (directly or in a nested slice), and allows deleting unused strategies', () => {
    const inlineMultiTf: Portfolio = {
      name: 'Multi-TF Trend',
      slices: [
        { kind: 'ticker', symbol: 'VT', weight: 70 },
        {
          kind: 'portfolio',
          weight: 30,
          portfolio: {
            name: 'IBIT',
            slices: [{ kind: 'ticker', symbol: 'IBIT', weight: 100 }],
            strategies: [STRAT_TREND_21_126_WEEKLY],
          },
        },
      ],
      strategies: [STRAT_DRIFT_3],
    };
    const state: PortfolioStoreState = {
      portfolios: [inlineMultiTf],
      backtests: [
        makeBacktest({
          portfolio: inlineMultiTf,
          overlay_strategies: [STRAT_DCA_WEEKLY_100],
        }),
      ],
      strategies: [STRAT_DRIFT_3, STRAT_TREND_21_126_WEEKLY, STRAT_DCA_WEEKLY_100],
    };

    // Both built-in (Drift ±3%) and nested-slice (Trend 21/126) strategies are blocked from deletion
    expect(
      portfolioStoreReducer(state, {
        type: 'DELETE_STRATEGY',
        targetKey: strategyKey(STRAT_TREND_21_126_WEEKLY),
      })
    ).toBe(state);
    expect(
      portfolioStoreReducer(state, {
        type: 'DELETE_STRATEGY',
        targetKey: strategyKey(STRAT_DRIFT_3),
      })
    ).toBe(state);

    // Unused-by-portfolios strategy (DCA overlay only) can be deleted while leaving the active backtest intact
    const afterDeleteDca = portfolioStoreReducer(state, {
      type: 'DELETE_STRATEGY',
      targetKey: strategyKey(STRAT_DCA_WEEKLY_100),
    });
    expect(afterDeleteDca.strategies.map(strategyKey)).toEqual([
      strategyKey(STRAT_DRIFT_3),
      strategyKey(STRAT_TREND_21_126_WEEKLY),
    ]);
    expect(afterDeleteDca.backtests[0].overlay_strategies).toEqual([STRAT_DCA_WEEKLY_100]);
  });

  it('upserts and removes backtests deterministically by content key', () => {
    const kai = makePortfolio('Kai Wealth', [['JAAA', 100]]);
    const btA = makeBacktest({ portfolio: kai, overlay_strategies: [STRAT_DRIFT_3] });
    const btB = makeBacktest({ portfolio: kai, overlay_strategies: [STRAT_DCA_WEEKLY_100] });

    const s1 = portfolioStoreReducer(
      { portfolios: [kai], backtests: [], strategies: [] },
      { type: 'UPSERT_BACKTEST', backtest: btA }
    );
    const s2 = portfolioStoreReducer(s1, { type: 'UPSERT_BACKTEST', backtest: btA });
    expect(s2.backtests).toHaveLength(1);

    const s3 = portfolioStoreReducer(s2, { type: 'UPSERT_BACKTEST', backtest: btB });
    expect(s3.backtests).toHaveLength(2);

    const s4 = portfolioStoreReducer(s3, {
      type: 'REMOVE_BACKTEST',
      targetKey: backtestKey(btA),
    });
    expect(s4.backtests).toHaveLength(1);
    expect(backtestKey(s4.backtests[0])).toBe(backtestKey(btB));
  });
});

describe('backtestCacheReducer', () => {
  it('tracks loading, ready, error, and fallback rekeying immutably via discriminated union', () => {
    const empty: BacktestCacheState = { bySpecKey: {}, fallbackByBacktestKey: {} };
    const snap = {
      start_date: '2024-01-02',
      end_date: '2024-01-04',
      subtitle: '100% SPY',
      expense_ratio_pct: 0.09,
      risk_free_rate: { kind: 'historical' as const },
      risk_free_rate_pct: 4.36,
      metrics: {
        cagr: 0.1,
        annualized_volatility: 0.12,
        max_drawdown: -0.05,
        max_drawdown_peak_date: '2024-01-02',
        max_drawdown_trough_date: '2024-01-03',
        sharpe_ratio: 0.9,
        total_return: 0.1,
        final_value: 11000,
        best_day: 0.02,
        worst_day: -0.01,
      },
      allocations: [{ ticker: 'SPY', weight: 100 }],
      rebalance_count: 0,
      rebalance_events: [],
      points: [],
    };

    const loading = backtestCacheReducer(empty, {
      type: 'MARK_LOADING',
      specKeys: ['spec-1', 'spec-2'],
    });
    expect(loading.bySpecKey['spec-1']).toEqual({ status: 'loading' });
    expect(empty.bySpecKey).toEqual({});

    const settled = backtestCacheReducer(loading, {
      type: 'STORE_RESULTS',
      ready: [{ specKey: 'spec-1', snapshot: snap, btKeys: ['bt-old'] }],
      failed: [{ specKey: 'spec-2', message: 'Upstream 500' }],
    });
    expect(settled.bySpecKey['spec-1']).toEqual({ status: 'ready', snapshot: snap });
    expect(settled.bySpecKey['spec-2']).toEqual({ status: 'error', message: 'Upstream 500' });
    expect(settled.fallbackByBacktestKey['bt-old']).toBe(snap);

    const rekeyed = backtestCacheReducer(settled, {
      type: 'REKEY_FALLBACKS',
      pairs: [['bt-old', 'bt-new']],
    });
    expect(rekeyed.fallbackByBacktestKey['bt-old']).toBeUndefined();
    expect(rekeyed.fallbackByBacktestKey['bt-new']).toBe(snap);

    const dropped = backtestCacheReducer(rekeyed, {
      type: 'DROP_FALLBACKS',
      keys: ['bt-new'],
    });
    expect(dropped.fallbackByBacktestKey).toEqual({});

    const cleared = backtestCacheReducer(dropped, { type: 'CLEAR_ERRORS' });
    expect(cleared.bySpecKey['spec-2']).toBeUndefined();
    expect(cleared.bySpecKey['spec-1']).toEqual({ status: 'ready', snapshot: snap });

    // Enforces LRU eviction cap at MAX_BACKTEST_CACHE_ENTRIES
    let bounded: BacktestCacheState = empty;
    for (let i = 0; i < MAX_BACKTEST_CACHE_ENTRIES + 5; i += 1) {
      bounded = backtestCacheReducer(bounded, {
        type: 'STORE_RESULTS',
        ready: [{ specKey: `spec-${i}`, snapshot: snap, btKeys: [`bt-${i}`] }],
        failed: [],
      });
    }
    expect(Object.keys(bounded.bySpecKey)).toHaveLength(MAX_BACKTEST_CACHE_ENTRIES);
    expect(bounded.bySpecKey['spec-0']).toBeUndefined();
    expect(bounded.bySpecKey[`spec-${MAX_BACKTEST_CACHE_ENTRIES + 4}`]).toBeDefined();
  });
});

describe('portfolioStoreReducer HYDRATE_FROM_URL', () => {
  it('replaces ephemeral URL portfolios and backtests on popstate while preserving user-saved portfolios and strategies', () => {
    const savedPortfolio = makePortfolio('My Saved Core', [
      ['VTI', 70],
      ['BND', 30],
    ]);
    const urlAPortfolio = makePortfolio('Shared Link A', [
      ['SPY', 60],
      ['GLDM', 40],
    ]);
    const urlBPortfolio = makePortfolio('Shared Link B', [
      ['QQQ', 50],
      ['SGOV', 50],
    ]);
    const urlABacktest = makeBacktest({
      portfolio: urlAPortfolio,
      overlay_strategies: [STRAT_DRIFT_3],
      benchmark_ticker: 'VT',
    });
    const urlBBacktest = makeBacktest({
      portfolio: urlBPortfolio,
      overlay_strategies: [STRAT_TREND_21_126_WEEKLY],
      benchmark_ticker: 'SPY',
    });

    const stateOnUrlA: PortfolioStoreState = {
      portfolios: [savedPortfolio, urlAPortfolio],
      backtests: [urlABacktest],
      strategies: [STRAT_DCA_WEEKLY_100],
      ephemeralPortfolioKeys: [portfolioKey(urlAPortfolio)],
      fallbackBenchmarkTickers: ['VT'],
    };

    const searchB = `?${buildChartSearchParams(
      ['SPY'],
      { SPY: false, [backtestKey(urlBBacktest)]: false },
      'log',
      false,
      { startDate: '2021-01-01', endDate: '2024-12-31' },
      [urlBBacktest],
      backtestKey(urlBBacktest),
      null
    ).toString()}`;

    const stateOnUrlB = portfolioStoreReducer(stateOnUrlA, {
      type: 'HYDRATE_FROM_URL',
      search: searchB,
    });

    // User-saved portfolio and strategies are strictly preserved
    expect(stateOnUrlB.portfolios.map((p) => p.name)).toEqual([
      'My Saved Core',
      'Shared Link B',
    ]);
    expect(stateOnUrlB.strategies).toEqual([STRAT_DCA_WEEKLY_100]);
    // Ephemeral portfolio from URL A was evicted and replaced by URL B's ephemeral portfolio
    expect(stateOnUrlB.ephemeralPortfolioKeys).toEqual([portfolioKey(urlBPortfolio)]);
    expect(stateOnUrlB.backtests.map((bt) => bt.portfolio.name)).toEqual(['Shared Link B']);
    expect(stateOnUrlB.fallbackBenchmarkTickers).toEqual(['SPY']);

    // Navigating back to URL A restores Shared Link A cleanly
    const searchA = `?${buildChartSearchParams(
      ['VT'],
      { VT: false, [backtestKey(urlABacktest)]: false },
      'linear',
      true,
      { startDate: '', endDate: '' },
      [urlABacktest],
      backtestKey(urlABacktest),
      null
    ).toString()}`;

    const backOnUrlA = portfolioStoreReducer(stateOnUrlB, {
      type: 'HYDRATE_FROM_URL',
      search: searchA,
    });

    expect(backOnUrlA.portfolios.map((p) => p.name)).toEqual([
      'My Saved Core',
      'Shared Link A',
    ]);
    expect(backOnUrlA.ephemeralPortfolioKeys).toEqual([portfolioKey(urlAPortfolio)]);
    expect(backOnUrlA.backtests.map((bt) => bt.portfolio.name)).toEqual(['Shared Link A']);
    expect(backOnUrlA.fallbackBenchmarkTickers).toEqual(['VT']);
  });
});
