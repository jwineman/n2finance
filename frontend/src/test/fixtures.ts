import type { Backtest } from '../lib/portfolioStore';
import type { BacktestResponse, PerformanceMetrics, Portfolio, Strategy } from '../types';

export const STRAT_DRIFT_3: Strategy = {
  kind: 'drift_band_rebalance',
  name: 'Drift Band ±3%',
  threshold_pct: 3,
};

export const STRAT_DRIFT_5: Strategy = {
  kind: 'drift_band_rebalance',
  name: 'Drift Band ±5%',
  threshold_pct: 5,
};

export const STRAT_DCA_WEEKLY_100: Strategy = {
  kind: 'dca',
  name: 'DCA +$100 Weekly',
  direction: 'contribute',
  amount: 100,
  frequency: 'weekly',
};

export const STRAT_RP_63_WEEKLY: Strategy = {
  kind: 'risk_parity',
  name: 'Risk Parity 63d Weekly',
  vol_lookback_days: 63,
  check_frequency: 'weekly',
};

export const STRAT_TREND_21_126_WEEKLY: Strategy = {
  kind: 'trend_following',
  name: 'Trend 21/126d Weekly',
  fast_lookback_days: 21,
  slow_lookback_days: 126,
  check_frequency: 'weekly',
  cash_ticker: null,
};

export const STRAT_VOL_15_63_WEEKLY_BREADTH: Strategy = {
  kind: 'volatility_targeting',
  name: 'Vol Target 15% 63d Weekly Breadth',
  target_vol_pct: 15,
  vol_lookback_days: 63,
  target_mode: 'breadth_scaled',
  check_frequency: 'weekly',
};

export function makePortfolio(
  name: string,
  tickers: Array<[string, number]>,
  strategies?: Strategy[]
): Portfolio {
  return {
    name,
    slices: tickers.map(([symbol, weight]) => ({ kind: 'ticker' as const, symbol, weight })),
    ...(strategies && strategies.length > 0 ? { strategies } : {}),
  };
}

export function makeBacktest(overrides: Partial<Backtest> = {}): Backtest {
  return {
    portfolio: makePortfolio('Default', [
      ['VTI', 60],
      ['BND', 40],
    ]),
    overlay_strategies: [],
    initial_capital: 10000,
    risk_free_rate: { kind: 'historical' },
    align_to_benchmarks: true,
    start_date: null,
    end_date: null,
    ...overrides,
  };
}

export function makeMetrics(overrides: Partial<PerformanceMetrics> = {}): PerformanceMetrics {
  return {
    cagr: 0.11,
    annualized_volatility: 0.08,
    max_drawdown: -0.05,
    max_drawdown_peak_date: '2024-02-01',
    max_drawdown_trough_date: '2024-04-01',
    sharpe_ratio: 1.35,
    total_return: 0.23,
    final_value: 12300,
    best_day: 0.02,
    worst_day: -0.015,
    ...overrides,
  };
}

export function makeBacktestResponse(overrides: Partial<BacktestResponse> = {}): BacktestResponse {
  return {
    start_date: '2024-01-02',
    end_date: '2024-01-04',
    trading_days: 3,
    years: 1,
    initial_capital: 10000,
    risk_free_rate: { kind: 'historical' },
    risk_free_rate_pct: 0,
    limiting_ticker: 'VTI',
    ticker_coverage: [],
    portfolio: {
      label: '60% VTI · 40% BND',
      allocations: [
        { ticker: 'VTI', weight: 60 },
        { ticker: 'BND', weight: 40 },
      ],
      rebalance_count: 1,
      rebalance_events: [],
      expense_ratio_pct: 0.03,
      metrics: makeMetrics(),
    },
    benchmarks: [
      {
        ticker: 'VT',
        label: 'Global Stock Market',
        description: 'VT · Vanguard Total World Stock ETF',
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        same_window: true,
        expense_ratio_pct: 0.06,
        metrics: makeMetrics({ cagr: 0.09, sharpe_ratio: 0.8 }),
      },
    ],
    series: [
      { date: '2024-01-02', value: 10000, dd: 0 },
      { date: '2024-01-03', value: 10500, dd: 0 },
      { date: '2024-01-04', value: 10290, dd: -0.02 },
    ],
    benchmark_series: [
      {
        date: '2024-01-02',
        benchmarks: { VT: 10000 },
        benchmark_dds: { VT: 0 },
      },
      {
        date: '2024-01-03',
        benchmarks: { VT: 10100 },
        benchmark_dds: { VT: 0 },
      },
      {
        date: '2024-01-04',
        benchmarks: { VT: 10200 },
        benchmark_dds: { VT: 0 },
      },
    ],
    ...overrides,
  };
}

export function createMemoryStorage(): Storage {
  const data = new Map<string, string>();
  return {
    get length() {
      return data.size;
    },
    clear() {
      data.clear();
    },
    getItem(key: string) {
      return data.get(key) ?? null;
    },
    key(index: number) {
      return Array.from(data.keys())[index] ?? null;
    },
    removeItem(key: string) {
      data.delete(key);
    },
    setItem(key: string, value: string) {
      data.set(key, value);
    },
  };
}
