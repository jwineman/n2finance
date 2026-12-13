import { describe, expect, it } from 'vitest';
import { createDefaultPortfolioFormState } from '../lib/portfolioFormState';
import { DEFAULT_TAX_INPUTS } from '../lib/taxEstimate';
import { workspaceUiReducer, type WorkspaceUiState } from './BacktestWorkspaceContext';

function makeBaseState(overrides: Partial<WorkspaceUiState> = {}): WorkspaceUiState {
  return {
    activePage: 'backtest',
    backtestTab: 'chart',
    config: {
      selectedPortfolioKey: 'port-1',
      strategies: [],
      benchmarkTicker: 'VT',
      alignToBenchmarks: true,
      initialCapital: '10000',
      riskFreeRate: { kind: 'historical' },
    },
    activeBacktestKey: 'bt-old',
    hiddenSeries: { 'bt-old': false, VT: false },
    scale: 'linear',
    chartDateRange: { startDate: '', endDate: '' },
    dcaChartMode: 'dollar',
    showRebalances: true,
    selectedStrategyKey: 'bt-old',
    taxInputs: DEFAULT_TAX_INPUTS,
    rebalanceFilterState: {
      kind: 'scoped',
      portfolioKey: 'bt-old',
      filter: { strategy: 'Trend 21/126d Weekly', tradeSide: 'all', ticker: null },
    },
    pinnedRebalancesState: {
      portfolioKey: 'bt-old',
      dates: ['2024-02-01'],
    },
    builderExpanded: false,
    portfolioFormState: createDefaultPortfolioFormState(),
    ...overrides,
  };
}

describe('workspaceUiReducer', () => {
  it('atomically rekeys hiddenSeries, selection, filter, and pinned events on portfolio edit', () => {
    const state = makeBaseState();
    const next = workspaceUiReducer(state, {
      type: 'REKEY_BACKTESTS',
      pairs: [['bt-old', 'bt-new']],
      savedPortfolioKey: 'port-2',
    });

    expect(next.hiddenSeries).toEqual({ 'bt-new': false, VT: false });
    expect(next.activeBacktestKey).toBe('bt-new');
    expect(next.selectedStrategyKey).toBe('bt-new');
    expect(next.rebalanceFilterState).toEqual({
      kind: 'scoped',
      portfolioKey: 'bt-new',
      filter: { strategy: 'Trend 21/126d Weekly', tradeSide: 'all', ticker: null },
    });
    expect(next.pinnedRebalancesState).toEqual({
      portfolioKey: 'bt-new',
      dates: ['2024-02-01'],
    });
    expect(next.config.selectedPortfolioKey).toBe('port-2');
  });

  it('prunes hiddenSeries, selection, filter, and pinned events when removing a backtest', () => {
    const state = makeBaseState();
    const next = workspaceUiReducer(state, { type: 'REMOVE_BACKTEST', targetKey: 'bt-old' });

    expect(next.hiddenSeries).toEqual({ VT: false });
    expect(next.activeBacktestKey).toBeNull();
    expect(next.selectedStrategyKey).toBeNull();
    expect(next.rebalanceFilterState).toBeNull();
    expect(next.pinnedRebalancesState).toBeNull();
  });

  it('restores route and URL chart query parameters on popstate', () => {
    const state = makeBaseState();
    const next = workspaceUiReducer(state, {
      type: 'SYNC_POPSTATE',
      activePage: 'backtest',
      backtestTab: 'data',
      scale: 'log',
      chartDateRange: { startDate: '2020-01-01', endDate: '2024-12-31' },
      showRebalances: false,
      strategyFilter: 'Drift Band ±3%',
    });

    expect(next.backtestTab).toBe('data');
    expect(next.scale).toBe('log');
    expect(next.chartDateRange).toEqual({ startDate: '2020-01-01', endDate: '2024-12-31' });
    expect(next.showRebalances).toBe(false);
    expect(next.rebalanceFilterState).toEqual({
      kind: 'initial_url',
      strategy: 'Drift Band ±3%',
    });
  });
});
