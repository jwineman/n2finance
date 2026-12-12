import { describe, expect, it } from 'vitest';
import type { CommonBacktestView } from '../types';
import {
  makeBacktest,
  makeBacktestResponse,
  makeMetrics,
  makePortfolio,
  STRAT_DRIFT_3,
  STRAT_RP_63_WEEKLY,
  STRAT_TREND_21_126_WEEKLY,
  STRAT_VOL_15_63_WEEKLY_BREADTH,
} from '../test/fixtures';
import {
  backtestKey,
  buildBaseViewFromBenchmarks,
  buildBenchmarksResponseFromSingleBacktest,
  buildEmptyBaseView,
  collectUniqueBenchmarkTickers,
  combineBenchmarksResponses,
  dedupePortfolios,
  loadPortfolios,
  mergeBacktestsIntoView,
  persistPortfolios,
  PORTFOLIOS_STORAGE_KEY,
  removeBacktest,
  removeBacktestsForPortfolio,
  removePortfolio,
  savePortfolioByAllocationKey,
  snapshotFromResponse,
  upsertBacktest,
  upsertPortfolio,
  type Backtest,
  type BacktestSnapshot,
  type Portfolio,
} from './portfolioStore';
import { portfolioKey } from './strategyStore';

describe('portfolioStore persistence', () => {
  it('saves and reloads portfolios from localStorage and ignores corrupt JSON', () => {
    window.localStorage.clear();
    expect(loadPortfolios()).toEqual([]);

    const { items, saved } = upsertPortfolio(
      [],
      makePortfolio('Defensive Mix', [
        ['JAAA', 60],
        ['GLDM', 40],
      ])
    );

    persistPortfolios(items);
    const raw = window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY);
    expect(raw).not.toBeNull();

    const loaded = loadPortfolios();
    expect(loaded).toHaveLength(1);
    expect(portfolioKey(loaded[0])).toBe(portfolioKey(saved));
    expect(loaded[0].name).toBe('Defensive Mix');
    expect(loaded[0].slices).toEqual([
      { kind: 'ticker', symbol: 'JAAA', weight: 60 },
      { kind: 'ticker', symbol: 'GLDM', weight: 40 },
    ]);

    // Legacy localStorage entries with id/allocations/run-level fields migrate to immutable Portfolio values
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-9',
          name: 'Legacy Entry',
          allocations: [{ ticker: 'SPY', weight: 100 }],
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          rebalance_threshold_pct: 3,
          show_on_chart: true,
          saved_at: 123,
        },
      ])
    );
    const cleaned = loadPortfolios();
    expect(cleaned).toEqual([
      {
        name: 'Legacy Entry',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
    ]);

    window.localStorage.setItem(PORTFOLIOS_STORAGE_KEY, '{not-valid-json');
    expect(loadPortfolios()).toEqual([]);
  });

  it('updates an existing portfolio with the same name and appends distinct ones', () => {
    const first = upsertPortfolio([], makePortfolio('My Mix', [['SPY', 100]]));

    // Updating the same name replaces slices in place
    const updated = upsertPortfolio(
      first.items,
      makePortfolio('my mix', [
        ['SPY', 70],
        ['TLT', 30],
      ])
    );
    expect(updated.items).toHaveLength(1);
    expect(updated.items[0].slices).toHaveLength(2);

    // Adding a second differently-named portfolio appends a new entry
    const second = upsertPortfolio(
      updated.items,
      makePortfolio('Gold Hedge', [
        ['VT', 70],
        ['GLDM', 30],
      ])
    );
    expect(second.items).toHaveLength(2);
    expect(portfolioKey(second.saved)).not.toBe(portfolioKey(updated.saved));

    const afterRemove = removePortfolio(second.items, portfolioKey(updated.saved));
    expect(afterRemove.map((p) => p.name)).toEqual(['Gold Hedge']);
  });

  it('merges backtest snapshots directly into CommonBacktestView series and entries', () => {
    const resp = makeBacktestResponse();
    const baseView: CommonBacktestView = {
      start_date: resp.start_date,
      end_date: resp.end_date,
      years: resp.years,
      initial_capital: resp.initial_capital,
      risk_free_rate_pct: resp.risk_free_rate_pct,
      entries: resp.benchmarks.map((b) => ({ kind: 'benchmark', ...b })),
      series: (resp.benchmark_series ?? []).map((pt) => ({ ...pt, rebalanced: false })),
    };

    const portfolio = makePortfolio('Defensive Mix', [
      ['VTI', 60],
      ['BND', 40],
    ]);
    const backtest = makeBacktest({ portfolio });
    const btKey = backtestKey(backtest);

    const snapshot = snapshotFromResponse(resp, portfolio.name);
    const merged = mergeBacktestsIntoView(baseView, [backtest], {
      [btKey]: snapshot,
    });

    expect(merged.entries.map((b) => b.ticker)).toEqual([btKey, 'VT']);
    expect(merged.entries[0].label).toBe('Defensive Mix');
    expect(merged.entries[0].kind).toBe('backtest');
    if (merged.entries[0].kind === 'backtest') {
      expect(merged.entries[0].color).toBeTruthy();
    }

    expect(merged.series[0].benchmarks[btKey]).toBeCloseTo(10000, 6);
    expect(merged.series[1].benchmarks[btKey]).toBeCloseTo(10500, 6);
    expect(merged.series[2].benchmark_dds[btKey]).toBeCloseTo(-0.02, 6);
  });

  it('aligns all visible curves and metrics to the youngest visible series when alignToCommonWindow is true', () => {
    const baseView: CommonBacktestView = {
      start_date: '2020-01-02',
      end_date: '2024-01-04',
      years: 4.0,
      initial_capital: 10000,
      risk_free_rate_pct: 0,
      entries: [
        {
          kind: 'benchmark',
          ticker: 'VT',
          label: 'Global Stock Market',
          description: 'VT',
          start_date: '2020-01-02',
          end_date: '2024-01-04',
          same_window: true,
          expense_ratio_pct: 0.06,
          metrics: makeMetrics({ final_value: 18000, total_return: 0.8 }),
        },
      ],
      series: [
        { date: '2020-01-02', benchmarks: { VT: 10000 }, benchmark_dds: { VT: 0 }, rebalanced: false },
        { date: '2022-01-03', benchmarks: { VT: 15000 }, benchmark_dds: { VT: 0 }, rebalanced: false },
        { date: '2023-01-03', benchmarks: { VT: 13500 }, benchmark_dds: { VT: -0.1 }, rebalanced: false },
        { date: '2024-01-04', benchmarks: { VT: 18000 }, benchmark_dds: { VT: 0 }, rebalanced: false },
      ],
    };

    const youngerPortfolio = makePortfolio('Kai Wealth', [['USFR', 100]]);
    const youngerBt = makeBacktest({ portfolio: youngerPortfolio });
    const btKey = backtestKey(youngerBt);

    const youngerResp = makeBacktestResponse({
      start_date: '2022-01-03',
      end_date: '2024-01-04',
      years: 2.0,
      series: [
        { date: '2022-01-03', value: 10000, dd: 0 },
        { date: '2023-01-03', value: 10800, dd: 0 },
        { date: '2024-01-04', value: 12000, dd: 0 },
      ],
    });
    const snapshot = snapshotFromResponse(youngerResp, youngerPortfolio.name);

    // Same Window enabled with btKey visible -> trims and rebases VT to 2022-01-03 ($10,000)
    const aligned = mergeBacktestsIntoView(
      baseView,
      [youngerBt],
      { [btKey]: snapshot },
      { hidden: { [btKey]: false, VT: false }, alignToCommonWindow: true }
    );

    expect(aligned.start_date).toBe('2022-01-03');
    expect(aligned.end_date).toBe('2024-01-04');
    expect(aligned.series).toHaveLength(3);
    expect(aligned.series[0].date).toBe('2022-01-03');
    expect(aligned.series[0].benchmarks['VT']).toBeCloseTo(10000, 6);
    expect(aligned.series[0].benchmarks[btKey]).toBeCloseTo(10000, 6);
    expect(aligned.series[2].benchmarks['VT']).toBeCloseTo(12000, 6); // 18000/15000 * 10000

    const vtBench = aligned.entries.find((b) => b.ticker === 'VT');
    expect(vtBench?.same_window).toBe(true);
    expect(vtBench?.start_date).toBe('2022-01-03');
    expect(vtBench?.metrics.final_value).toBeCloseTo(12000, 4);
    expect(vtBench?.metrics.total_return).toBeCloseTo(0.2, 4);
    expect(vtBench?.metrics.max_drawdown).toBeCloseTo(-0.1, 4);

    // When btKey is hidden, it does NOT shrink the window
    const withHidden = mergeBacktestsIntoView(
      baseView,
      [youngerBt],
      { [btKey]: snapshot },
      { hidden: { [btKey]: true, VT: false }, alignToCommonWindow: true }
    );
    expect(withHidden.start_date).toBe('2020-01-02');
    expect(withHidden.series).toHaveLength(4);

    // When alignToCommonWindow is false (Full History), keeps full 2020 window and flags mismatch
    const fullHistory = mergeBacktestsIntoView(
      baseView,
      [youngerBt],
      { [btKey]: snapshot },
      { hidden: { [btKey]: false, VT: false }, alignToCommonWindow: false }
    );
    expect(fullHistory.start_date).toBe('2020-01-02');
    expect(fullHistory.entries.find((b) => b.ticker === btKey)?.same_window).toBe(false);
  });

  it('switches DCA backtest metrics and drawdown curves between Money-Weighted and Time-Weighted modes', () => {
    const baseView: CommonBacktestView = {
      start_date: '2024-01-02',
      end_date: '2024-01-04',
      years: 1,
      initial_capital: 10000,
      risk_free_rate_pct: 0,
      entries: [],
      series: [
        { date: '2024-01-02', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
        { date: '2024-01-03', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
        { date: '2024-01-04', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
      ],
    };

    const dcaPortfolio = makePortfolio('SPY + $100/wk DCA', [['SPY', 100]]);
    const dcaBt = makeBacktest({ portfolio: dcaPortfolio });
    const btKey = backtestKey(dcaBt);

    const dcaResp = makeBacktestResponse({
      start_date: '2024-01-02',
      end_date: '2024-01-04',
      portfolio: {
        label: 'SPY + $100/wk DCA',
        allocations: [{ ticker: 'SPY', weight: 100 }],
        rebalance_count: 1,
        rebalance_events: [],
        expense_ratio_pct: 0.09,
        metrics: makeMetrics({ cagr: 0.1, max_drawdown: -0.34, final_value: 75000 }),
      },
      dca_summary: {
        total_contributed: 80000,
        total_withdrawn: 0,
        net_invested: 90000,
        ending_value: 349000,
        dollar_gain: 259000,
        benchmark_ending_values: {},
        money_weighted_metrics: makeMetrics({
          cagr: 0.145,
          max_drawdown: -0.28,
          final_value: 349000,
          total_return: 2.877,
        }),
      },
      series: [
        { date: '2024-01-02', value: 10000, dd: 0, dca_value: 10000, dca_dd: 0, net_invested: 10000 },
        {
          date: '2024-01-03',
          value: 6600,
          dd: -0.34,
          dca_value: 7200,
          dca_dd: -0.28,
          net_invested: 10100,
        },
        {
          date: '2024-01-04',
          value: 75000,
          dd: 0,
          dca_value: 349000,
          dca_dd: 0,
          net_invested: 90000,
        },
      ],
    });

    const snap = snapshotFromResponse(dcaResp, dcaPortfolio.name);

    const moneyWeighted = mergeBacktestsIntoView(
      baseView,
      [dcaBt],
      { [btKey]: snap },
      { hidden: { [btKey]: false }, dcaMode: 'dollar' }
    );
    expect(moneyWeighted.entries[0].metrics.cagr).toBeCloseTo(0.145, 4);
    expect(moneyWeighted.entries[0].metrics.max_drawdown).toBeCloseTo(-0.28, 4);
    expect(moneyWeighted.entries[0].metrics.final_value).toBeCloseTo(349000, 4);
    expect(moneyWeighted.series[1].benchmark_dds[btKey]).toBeCloseTo(-0.28, 4);

    const timeWeighted = mergeBacktestsIntoView(
      baseView,
      [dcaBt],
      { [btKey]: snap },
      { hidden: { [btKey]: false }, dcaMode: 'twr' }
    );
    expect(timeWeighted.entries[0].metrics.cagr).toBeCloseTo(0.1, 4);
    expect(timeWeighted.entries[0].metrics.max_drawdown).toBeCloseTo(-0.34, 4);
    expect(timeWeighted.entries[0].metrics.final_value).toBeCloseTo(75000, 4);
    expect(timeWeighted.series[1].benchmark_dds[btKey]).toBeCloseTo(-0.34, 4);
  });

  it('recomputes Money-Weighted XIRR, dollar drawdown, and Sharpe when a DCA backtest is sliced to a narrower window', () => {
    const baseView: CommonBacktestView = {
      start_date: '2022-01-03',
      end_date: '2024-01-04',
      years: 2,
      initial_capital: 10000,
      risk_free_rate_pct: 0,
      entries: [],
      series: [
        { date: '2022-01-03', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
        { date: '2023-01-03', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
        { date: '2023-07-03', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
        { date: '2024-01-04', benchmarks: {}, benchmark_dds: {}, rebalanced: false },
      ],
    };

    const dcaPortfolio = makePortfolio('SPY + DCA', [['SPY', 100]]);
    const dcaBt = makeBacktest({ portfolio: dcaPortfolio });
    const btKey = backtestKey(dcaBt);

    const dcaResp = makeBacktestResponse({
      start_date: '2020-01-02',
      end_date: '2024-01-04',
      years: 4,
      portfolio: {
        label: 'SPY + DCA',
        allocations: [{ ticker: 'SPY', weight: 100 }],
        rebalance_count: 2,
        rebalance_events: [],
        expense_ratio_pct: 0.09,
        metrics: makeMetrics({ cagr: 0.05, max_drawdown: -0.5, final_value: 12000 }),
      },
      dca_summary: {
        total_contributed: 13000,
        total_withdrawn: 0,
        net_invested: 23000,
        ending_value: 36000,
        dollar_gain: 13000,
        benchmark_ending_values: {},
        money_weighted_metrics: makeMetrics({
          cagr: 0.12,
          max_drawdown: -0.2,
          final_value: 36000,
          total_return: 0.565,
        }),
      },
      series: [
        { date: '2020-01-02', value: 8000, dd: 0, dca_value: 8000, dca_dd: 0, net_invested: 8000 },
        { date: '2022-01-03', value: 10000, dd: 0, dca_value: 10000, dca_dd: 0, net_invested: 10000 },
        {
          date: '2023-01-03',
          value: 5000,
          dd: -0.5,
          dca_value: 8000,
          dca_dd: -0.2,
          net_invested: 13000,
        },
        {
          date: '2023-07-03',
          value: 5000,
          dd: -0.5,
          dca_value: 18000,
          dca_dd: 0,
          net_invested: 23000,
        },
        {
          date: '2024-01-04',
          value: 10000,
          dd: 0,
          dca_value: 36000,
          dca_dd: 0,
          net_invested: 23000,
        },
      ],
    });

    const snap = snapshotFromResponse(dcaResp, dcaPortfolio.name);

    const mwView = mergeBacktestsIntoView(
      baseView,
      [dcaBt],
      { [btKey]: snap },
      {
        hidden: { [btKey]: false },
        dcaMode: 'dollar',
        dateRange: { startDate: '2022-01-03' },
      }
    );
    const twrView = mergeBacktestsIntoView(
      baseView,
      [dcaBt],
      { [btKey]: snap },
      {
        hidden: { [btKey]: false },
        dcaMode: 'twr',
        dateRange: { startDate: '2022-01-03' },
      }
    );

    const mwMetrics = mwView.entries[0].metrics;
    const twrMetrics = twrView.entries[0].metrics;

    // Time-weighted sees 10k -> 5k -> 5k -> 10k (0% CAGR, -50% DD)
    expect(twrMetrics.cagr).toBeCloseTo(0, 4);
    expect(twrMetrics.max_drawdown).toBeCloseTo(-0.5, 4);
    expect(twrView.series[1].benchmark_dds[btKey]).toBeCloseTo(-0.5, 4);

    // Money-weighted must NOT fall back to TWR when window is sliced:
    expect(mwMetrics.cagr).toBeGreaterThan(0.25);
    expect(mwMetrics.max_drawdown).toBeCloseTo(-0.2, 4);
    expect(mwMetrics.final_value).toBeCloseTo(36000, 4);
    const expectedMwSharpe =
      twrMetrics.sharpe_ratio +
      (mwMetrics.cagr - twrMetrics.cagr) / twrMetrics.annualized_volatility;
    expect(mwMetrics.sharpe_ratio).toBeGreaterThan(twrMetrics.sharpe_ratio);
    expect(mwMetrics.sharpe_ratio).toBeCloseTo(expectedMwSharpe, 6);
    expect(mwMetrics.annualized_volatility).toBeCloseTo(twrMetrics.annualized_volatility, 6);
    expect(mwView.series[1].benchmark_dds[btKey]).toBeCloseTo(-0.2, 4);
  });

  it('filters full-history series by graph dateRange and rebases metrics', () => {
    const baseView: CommonBacktestView = {
      start_date: '2019-01-02',
      end_date: '2024-01-04',
      years: 5,
      initial_capital: 10000,
      risk_free_rate_pct: 0,
      entries: [
        {
          kind: 'benchmark',
          ticker: 'SPY',
          label: 'S&P 500',
          description: 'S&P 500 ETF',
          start_date: '2019-01-02',
          end_date: '2024-01-04',
          same_window: true,
          expense_ratio_pct: 0.09,
          metrics: makeMetrics({ final_value: 20000, total_return: 1.0 }),
        },
      ],
      series: [
        { date: '2019-01-02', benchmarks: { SPY: 10000 }, benchmark_dds: { SPY: 0 }, rebalanced: false },
        { date: '2020-01-02', benchmarks: { SPY: 12000 }, benchmark_dds: { SPY: 0 }, rebalanced: false },
        { date: '2022-01-03', benchmarks: { SPY: 16000 }, benchmark_dds: { SPY: 0 }, rebalanced: false },
        { date: '2023-01-03', benchmarks: { SPY: 14400 }, benchmark_dds: { SPY: -0.1 }, rebalanced: false },
        { date: '2024-01-04', benchmarks: { SPY: 20000 }, benchmark_dds: { SPY: 0 }, rebalanced: false },
      ],
    };

    // With no dateRange, SPY shows its full 2019-2024 history
    const fullSpy = mergeBacktestsIntoView(baseView, [], {}, {
      hidden: { SPY: false },
      alignToCommonWindow: true,
    });
    expect(fullSpy.start_date).toBe('2019-01-02');
    expect(fullSpy.end_date).toBe('2024-01-04');
    expect(fullSpy.series).toHaveLength(5);

    // Filtering graph dateRange to 2020-01-02 -> 2023-01-03 rebases SPY to $10,000 on 2020-01-02
    const filtered = mergeBacktestsIntoView(baseView, [], {}, {
      hidden: { SPY: false },
      alignToCommonWindow: true,
      dateRange: { startDate: '2020-01-02', endDate: '2023-01-03' },
    });
    expect(filtered.start_date).toBe('2020-01-02');
    expect(filtered.end_date).toBe('2023-01-03');
    expect(filtered.series).toHaveLength(3);
    expect(filtered.series[0].benchmarks['SPY']).toBeCloseTo(10000, 4);
    expect(filtered.series[2].benchmarks['SPY']).toBeCloseTo(12000, 4); // 14400 / 12000 * 10000
    const spyBench = filtered.entries.find((b) => b.ticker === 'SPY');
    expect(spyBench?.metrics.final_value).toBeCloseTo(12000, 4);
    expect(spyBench?.metrics.total_return).toBeCloseTo(0.2, 4);
    expect(spyBench?.metrics.max_drawdown).toBeCloseTo(-0.1, 4);
  });

  it('uses (name, slices, strategies) as a unique key and deduplicates existing portfolios', () => {
    // First save creates "Kai Wealth"
    const r1 = savePortfolioByAllocationKey(
      [],
      makePortfolio('Kai Wealth', [
        ['JAAA', 40],
        ['GLDM', 60],
      ])
    );
    expect(r1.ok).toBe(true);
    if (!r1.ok) throw new Error('expected ok');
    expect(r1.created).toBe(true);
    expect(r1.saved.name).toBe('Kai Wealth');
    expect(r1.items).toHaveLength(1);

    // Same name + SAME slices (even in different ticker order) -> reuses without creating a new object
    const rSame = savePortfolioByAllocationKey(
      r1.items,
      makePortfolio('kai wealth', [
        ['GLDM', 60],
        ['JAAA', 40],
      ])
    );
    expect(rSame.ok).toBe(true);
    if (!rSame.ok) throw new Error('expected ok');
    expect(rSame.created).toBe(false);
    expect(rSame.items).toHaveLength(1);
    expect(portfolioKey(rSame.saved)).toBe(portfolioKey(r1.saved));

    // Same name + DIFFERENT slices -> returns an error requiring a different name
    const rConflict = savePortfolioByAllocationKey(
      rSame.items,
      makePortfolio('Kai Wealth', [
        ['JAAA', 50],
        ['GLDM', 50],
      ])
    );
    expect(rConflict.ok).toBe(false);
    if (rConflict.ok) throw new Error('expected conflict error');
    expect(rConflict.error).toMatch(/already exists with different allocations/i);

    // Different name + different slices succeeds
    const r2 = savePortfolioByAllocationKey(
      rSame.items,
      makePortfolio('Kai Wealth Aggressive', [
        ['JAAA', 50],
        ['GLDM', 50],
      ])
    );
    expect(r2.ok).toBe(true);
    if (!r2.ok) throw new Error('expected ok');
    expect(r2.items).toHaveLength(2);

    // Different name + IDENTICAL allocations and built-in strategies -> errors (prevents "Trend Following 2" duplicates)
    const rpStrat = STRAT_RP_63_WEEKLY;
    const trendStrat = STRAT_TREND_21_126_WEEKLY;
    const volStrat = STRAT_VOL_15_63_WEEKLY_BREADTH;
    const rTrend1 = savePortfolioByAllocationKey(
      [],
      makePortfolio(
        'Trend Following',
        [
          ['SPY', 60],
          ['IEF', 15],
          ['GLD', 15],
          ['IBIT', 10],
        ],
        [rpStrat, trendStrat, volStrat]
      )
    );
    expect(rTrend1.ok).toBe(true);
    if (!rTrend1.ok) throw new Error('expected ok');

    const rTrend2Identical = savePortfolioByAllocationKey(
      rTrend1.items,
      makePortfolio(
        'Trend Following 2',
        [
          ['SPY', 60],
          ['IEF', 15],
          ['GLD', 15],
          ['IBIT', 10],
        ],
        [volStrat, rpStrat, trendStrat] // order-independent
      )
    );
    expect(rTrend2Identical.ok).toBe(false);
    if (rTrend2Identical.ok) throw new Error('expected identical portfolio error');
    expect(rTrend2Identical.error).toMatch(/identical portfolio.*"Trend Following"/i);

    // Different name + identical allocations + DIFFERENT built-in strategies -> succeeds!
    const rTrend2DifferentStrats = savePortfolioByAllocationKey(
      rTrend1.items,
      makePortfolio(
        'Trend Following 2',
        [
          ['SPY', 60],
          ['IEF', 15],
          ['GLD', 15],
          ['IBIT', 10],
        ],
        [rpStrat, trendStrat]
      )
    );
    expect(rTrend2DifferentStrats.ok).toBe(true);
    if (!rTrend2DifferentStrats.ok) throw new Error('expected ok');
    expect(rTrend2DifferentStrats.items).toHaveLength(2);

    // dedupePortfolios collapses existing identical duplicates cleanly by content key
    const blended: Portfolio = {
      name: 'Blended',
      slices: [
        { kind: 'ticker', symbol: 'VTI', weight: 50 },
        { kind: 'portfolio', portfolio: rTrend1.saved, weight: 50 },
      ],
    };
    const deduped = dedupePortfolios([
      rTrend1.saved,
      { ...rTrend1.saved, name: 'Trend Following 2' },
      blended,
    ]);
    expect(deduped.changed).toBe(true);
    expect(deduped.portfolios.map((p) => p.name)).toEqual(['Trend Following', 'Blended']);
    expect(deduped.portfolios[1].slices[1]).toEqual({
      kind: 'portfolio',
      portfolio: rTrend1.saved,
      weight: 50,
    });
  });

  it('builds a benchmark-only view, upserts/removes backtests by content key, and merges backtests cleanly', () => {
    const resp = makeBacktestResponse();
    const baseView = buildBaseViewFromBenchmarks({
      start_date: '2024-01-02',
      end_date: '2024-01-04',
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      risk_free_rate_pct: 4.36,
      benchmarks: resp.benchmarks,
      series: resp.benchmark_series ?? [],
    });

    const savedRes = savePortfolioByAllocationKey(
      [],
      makePortfolio('Clean Mix', [
        ['VTI', 60],
        ['BND', 40],
      ])
    );
    expect(savedRes.ok).toBe(true);
    if (!savedRes.ok) return;
    expect(savedRes.saved.slices).toEqual([
      { kind: 'ticker', symbol: 'VTI', weight: 60 },
      { kind: 'ticker', symbol: 'BND', weight: 40 },
    ]);

    const drift3 = STRAT_DRIFT_3;
    const bt1 = upsertBacktest([], {
      portfolio: savedRes.saved,
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    const bt2 = upsertBacktest(bt1.items, {
      portfolio: savedRes.saved,
      overlay_strategies: [drift3],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    const bt1Key = backtestKey(bt1.backtest);
    expect(bt1Key).toMatch(/^bt-[0-9a-f]{16}$/);
    expect(bt2.items).toHaveLength(2);
    const afterRemoveOne = removeBacktest(bt2.items, bt1Key);
    expect(afterRemoveOne).toHaveLength(1);
    expect(afterRemoveOne[0].overlay_strategies).toEqual([drift3]);
    expect(removeBacktestsForPortfolio(afterRemoveOne, portfolioKey(savedRes.saved))).toEqual([]);

    const snap = snapshotFromResponse(resp, 'Clean Mix');
    expect(snap.limiting_ticker).toBe('VTI');

    const merged = mergeBacktestsIntoView(baseView, bt1.items, { [bt1Key]: snap });
    expect(merged.entries.map((b) => b.ticker)).toEqual([bt1Key, 'VT']);
    expect(merged.series[1].benchmarks[bt1Key]).toBeCloseTo(10500, 6);
  });

  it('recomputes annualized dividend yield for backtests and benchmarks when slicing to a narrower dateRange', () => {
    const baseView: CommonBacktestView = {
      start_date: '2023-01-02',
      end_date: '2025-01-02',
      years: 2,
      initial_capital: 10000,
      risk_free_rate_pct: 0,
      entries: [
        {
          kind: 'benchmark',
          ticker: 'VT',
          label: 'Global Stock Market',
          description: 'VT',
          start_date: '2023-01-02',
          end_date: '2025-01-02',
          same_window: true,
          expense_ratio_pct: 0.07,
          metrics: makeMetrics({ dividend_yield: 0.02 }),
        },
      ],
      series: [
        { date: '2023-01-02', benchmarks: { VT: 10000 }, benchmark_dds: { VT: 0 }, rebalanced: false },
        {
          date: '2023-07-03',
          benchmarks: { VT: 10500 },
          benchmark_dds: { VT: 0 },
          benchmark_divs: { VT: 0.01 },
          rebalanced: false,
        },
        {
          date: '2024-01-02',
          benchmarks: { VT: 11000 },
          benchmark_dds: { VT: 0 },
          benchmark_divs: { VT: 0.01 },
          rebalanced: false,
        },
        {
          date: '2024-07-02',
          benchmarks: { VT: 11500 },
          benchmark_dds: { VT: 0 },
          benchmark_divs: { VT: 0.015 },
          rebalanced: false,
        },
        {
          date: '2025-01-02',
          benchmarks: { VT: 12000 },
          benchmark_dds: { VT: 0 },
          benchmark_divs: { VT: 0.015 },
          rebalanced: false,
        },
      ],
    };

    const portfolio = makePortfolio('Income Mix', [['JAAA', 100]]);
    const bt: Backtest = {
      portfolio,
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'fixed', rate_pct: 0 },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };
    const btKey = backtestKey(bt);
    const snap: BacktestSnapshot = {
      start_date: '2023-01-02',
      end_date: '2025-01-02',
      subtitle: 'Buy & Hold',
      expense_ratio_pct: 0.2,
      risk_free_rate_pct: 0,
      metrics: makeMetrics({ dividend_yield: 0.04 }),
      allocations: [{ ticker: 'JAAA', weight: 100 }],
      rebalance_count: 0,
      rebalance_events: [],
      points: [
        { date: '2023-01-02', value: 10000, dd: 0 },
        { date: '2023-07-03', value: 10200, dd: 0, div_yield: 0.02 },
        { date: '2024-01-02', value: 10400, dd: 0, div_yield: 0.02 },
        { date: '2024-07-02', value: 10700, dd: 0, div_yield: 0.03 },
        { date: '2025-01-02', value: 11000, dd: 0, div_yield: 0.03 },
      ],
    };

    // Slice to 2024-01-02 -> 2025-01-02 (~1.002 yrs): VT receives 0.015 + 0.015 = 3.0%,
    // Income Mix receives 0.03 + 0.03 = 6.0% (entry date 2024-01-02 payout is excluded).
    const sliced = mergeBacktestsIntoView(
      baseView,
      [bt],
      { [btKey]: snap },
      { dateRange: { startDate: '2024-01-02', endDate: '2025-01-02' } }
    );
    const slicedBt = sliced.entries.find((b) => b.ticker === btKey)!;
    const slicedVt = sliced.entries.find((b) => b.ticker === 'VT')!;
    expect(slicedBt.metrics.dividend_yield).toBeCloseTo(0.06, 3);
    expect(slicedVt.metrics.dividend_yield).toBeCloseTo(0.03, 3);
  });

  it('builds a single-benchmark response from any backtest ticker and merges backtests with zero benchmarks', () => {
    const vtResp = makeBacktestResponse({
      portfolio: {
        label: '100% VT',
        allocations: [{ ticker: 'VT', weight: 100 }],
        rebalance_count: 0,
        rebalance_events: [],
        expense_ratio_pct: 0.06,
        metrics: makeMetrics({ sharpe_ratio: 1.05 }),
      },
      ticker_coverage: [
        {
          ticker: 'VT',
          proxy_ticker: null,
          name: 'Vanguard Total World Stock ETF',
          first_date: '2024-01-02',
          last_date: '2024-01-04',
          total_rows: 3,
          origin: 'cache',
        },
      ],
    });
    const vtBench = buildBenchmarksResponseFromSingleBacktest('vt', vtResp);
    expect(vtBench.benchmarks).toHaveLength(1);
    expect(vtBench.benchmarks[0].ticker).toBe('VT');
    expect(vtBench.benchmarks[0].label).toBe('Global Stock Market');
    expect(vtBench.series[1].benchmarks['VT']).toBeCloseTo(10500, 6);

    const customBench = buildBenchmarksResponseFromSingleBacktest('vti', vtResp);
    expect(customBench.benchmarks[0].ticker).toBe('VTI');
    expect(customBench.benchmarks[0].label).toBe('VTI');

    // Merging a backtest onto an empty benchmark base view still builds a complete CommonBacktestView
    const portfolio = makePortfolio('Solo Portfolio', [['VTI', 100]]);
    const bt = makeBacktest({ portfolio });
    const btKey = backtestKey(bt);
    const snap = snapshotFromResponse(vtResp, portfolio.name);
    const soloView = mergeBacktestsIntoView(buildEmptyBaseView(), [bt], { [btKey]: snap });
    expect(soloView.entries.map((e) => e.ticker)).toEqual([btKey]);
    expect(soloView.start_date).toBe('2024-01-02');
    expect(soloView.end_date).toBe('2024-01-04');
    expect(soloView.series).toHaveLength(3);
  });

  it('collects deduplicated benchmark tickers across enabled backtests and combines multiple benchmark responses', () => {
    const btA = makeBacktest({
      portfolio: makePortfolio('Mix A', [['VTI', 100]]),
      benchmark_ticker: 'VT',
    });
    const btB = makeBacktest({
      portfolio: makePortfolio('Mix B', [['QQQ', 100]]),
      benchmark_ticker: 'spy',
    });
    const btC = makeBacktest({
      portfolio: makePortfolio('Mix C', [['BND', 100]]),
      benchmark_ticker: 'VT',
    });

    expect(collectUniqueBenchmarkTickers([btA, btB, btC])).toEqual(['VT', 'SPY']);
    expect(collectUniqueBenchmarkTickers([btA, btC])).toEqual(['VT']);
    expect(collectUniqueBenchmarkTickers([], ['QQQ', 'VT', 'QQQ'])).toEqual(['QQQ', 'VT']);

    const vtResp = buildBenchmarksResponseFromSingleBacktest(
      'VT',
      makeBacktestResponse({
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        series: [
          { date: '2024-01-02', value: 10000, dd: 0 },
          { date: '2024-01-03', value: 10100, dd: 0 },
          { date: '2024-01-04', value: 10200, dd: 0 },
        ],
      })
    );
    const spyResp = buildBenchmarksResponseFromSingleBacktest(
      'SPY',
      makeBacktestResponse({
        start_date: '2024-01-03',
        end_date: '2024-01-05',
        series: [
          { date: '2024-01-03', value: 10000, dd: 0 },
          { date: '2024-01-04', value: 10300, dd: 0 },
          { date: '2024-01-05', value: 10400, dd: 0 },
        ],
      })
    );

    // Passing VT twice + SPY once deduplicates VT and merges all trading dates chronologically
    const combined = combineBenchmarksResponses([vtResp, spyResp, vtResp])!;
    expect(combined.benchmarks.map((b) => b.ticker)).toEqual(['VT', 'SPY']);
    expect(combined.start_date).toBe('2024-01-02');
    expect(combined.end_date).toBe('2024-01-05');
    expect(combined.series.map((p) => p.date)).toEqual([
      '2024-01-02',
      '2024-01-03',
      '2024-01-04',
      '2024-01-05',
    ]);
    expect(combined.series[1].benchmarks).toEqual({ VT: 10100, SPY: 10000 });
    expect(combined.series[3].benchmarks).toEqual({ SPY: 10400 });
  });

  it('forward-fills closed weekend/holiday dates for ETF series on mixed crypto+ETF charts without distorting ETF metrics', () => {
    // 5-day/week ETF benchmark (Fri 2026-10-09 -> Mon 2026-10-12 -> Fri 2026-10-16)
    const vtResp = buildBenchmarksResponseFromSingleBacktest(
      'VT',
      makeBacktestResponse({
        start_date: '2026-10-09',
        end_date: '2026-10-16',
        series: [
          { date: '2026-10-09', value: 10000, dd: 0 },
          { date: '2026-10-12', value: 10200, dd: 0 },
          { date: '2026-10-16', value: 9900, dd: -0.02941176 },
        ],
      })
    );
    const baseView = buildBaseViewFromBenchmarks(vtResp);

    // 7-day/week crypto backtest spanning Thu 2026-10-08 through Sat 2026-10-17 (includes weekends
    // and starts 1 day BEFORE the ETF benchmark so we verify no back-filling before inception)
    const cryptoPortfolio = makePortfolio('Crypto', [['BTC-USD', 100]]);
    const cryptoBt = makeBacktest({ portfolio: cryptoPortfolio, benchmark_ticker: 'VT' });
    const cryptoKey = backtestKey(cryptoBt);
    const cryptoSnap = snapshotFromResponse(
      makeBacktestResponse({
        start_date: '2026-10-08',
        end_date: '2026-10-17',
        series: [
          { date: '2026-10-08', value: 10000, dd: 0 },
          { date: '2026-10-09', value: 10100, dd: 0 },
          { date: '2026-10-10', value: 9800, dd: -0.0297 }, // Saturday
          { date: '2026-10-11', value: 9950, dd: -0.0149 }, // Sunday
          { date: '2026-10-12', value: 10300, dd: 0 },
          { date: '2026-10-16', value: 9500, dd: -0.0777 },
          { date: '2026-10-17', value: 9200, dd: -0.1068 }, // Trailing Saturday after Friday close
        ],
      }),
      cryptoPortfolio.name
    );

    // 5-day/week ETF backtest (starts Mon 2026-10-12, ends Fri 2026-10-16)
    const etfPortfolio = makePortfolio('US Equities', [['VTI', 100]]);
    const etfBt = makeBacktest({ portfolio: etfPortfolio, benchmark_ticker: 'VT' });
    const etfKey = backtestKey(etfBt);
    const etfSnap = snapshotFromResponse(
      makeBacktestResponse({
        start_date: '2026-10-09',
        end_date: '2026-10-16',
        series: [
          { date: '2026-10-09', value: 10000, dd: 0, dca_value: 1000, net_invested: 1000 },
          { date: '2026-10-12', value: 10400, dd: 0, dca_value: 1040, net_invested: 1000 },
          { date: '2026-10-16', value: 10192, dd: -0.02, dca_value: 1019.2, net_invested: 1000 },
        ],
      }),
      etfPortfolio.name
    );

    const view = mergeBacktestsIntoView(
      baseView,
      [cryptoBt, etfBt],
      { [cryptoKey]: cryptoSnap, [etfKey]: etfSnap },
      { alignToCommonWindow: false }
    );

    const byDate = new Map(view.series.map((pt) => [pt.date, pt]));

    // Before ETF inception (Thu 2026-10-08): ETF benchmark & ETF backtest must stay undefined
    expect(byDate.get('2026-10-08')?.benchmarks['VT']).toBeUndefined();
    expect(byDate.get('2026-10-08')?.benchmarks[etfKey]).toBeUndefined();

    // Closed weekend (Sat 2026-10-10 & Sun 2026-10-11): ETF carries forward Friday's close, dd, and DCA value
    expect(byDate.get('2026-10-10')?.benchmarks['VT']).toBeCloseTo(10000, 6);
    expect(byDate.get('2026-10-11')?.benchmarks['VT']).toBeCloseTo(10000, 6);
    expect(byDate.get('2026-10-10')?.benchmark_dds['VT']).toBeCloseTo(0, 6);
    expect(byDate.get('2026-10-10')?.benchmarks[etfKey]).toBeCloseTo(10000, 6);
    expect(byDate.get('2026-10-11')?.benchmarks[etfKey]).toBeCloseTo(10000, 6);
    expect(byDate.get('2026-10-10')?.benchmarks_dca?.[etfKey]).toBeCloseTo(1000, 6);
    expect(byDate.get('2026-10-10')?.net_invested).toBeCloseTo(1000, 6);

    // Trailing Saturday right after Friday close (2026-10-17, 1 day after 2026-10-16): carried forward
    expect(byDate.get('2026-10-17')?.benchmarks['VT']).toBeCloseTo(9900, 6);
    expect(byDate.get('2026-10-17')?.benchmark_dds['VT']).toBeCloseTo(-0.02941176, 6);
    expect(byDate.get('2026-10-17')?.benchmarks[etfKey]).toBeCloseTo(10192, 6);
    expect(byDate.get('2026-10-17')?.benchmark_dds[etfKey]).toBeCloseTo(-0.02, 6);

    // Metrics must match computing strictly on ETF's real trading dates (no 0% weekend dilution!)
    const etfOnlyView = mergeBacktestsIntoView(
      baseView,
      [etfBt],
      { [etfKey]: etfSnap },
      { alignToCommonWindow: false }
    );
    const etfEntryWithCrypto = view.entries.find((e) => e.ticker === etfKey)!;
    const etfEntryAlone = etfOnlyView.entries.find((e) => e.ticker === etfKey)!;
    expect(etfEntryWithCrypto.metrics.annualized_volatility).toBeCloseTo(
      etfEntryAlone.metrics.annualized_volatility,
      8
    );
    expect(etfEntryWithCrypto.metrics.sharpe_ratio).toBeCloseTo(
      etfEntryAlone.metrics.sharpe_ratio,
      8
    );
  });
});
