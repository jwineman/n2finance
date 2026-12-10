import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { BenchmarkResult, PerformanceMetrics } from '../types';
import { StrategyKpiStrip } from './StrategyKpiStrip';

function makeMetrics(overrides: Partial<PerformanceMetrics> = {}): PerformanceMetrics {
  return {
    cagr: 0.0989,
    annualized_volatility: 0.075,
    max_drawdown: -0.05,
    max_drawdown_peak_date: '2024-02-01',
    max_drawdown_trough_date: '2024-04-01',
    sharpe_ratio: 0.92,
    total_return: 0.57,
    final_value: 15697,
    best_day: 0.02,
    worst_day: -0.015,
    ...overrides,
  };
}

describe('StrategyKpiStrip', () => {
  it('compares the selected strategy against the benchmark across all 4 KPI boxes with values and signed deltas', () => {
    const spyRef: BenchmarkResult = {
      ticker: 'SPY',
      label: 'S&P 500',
      description: 'SPY · SPDR S&P 500 ETF Trust',
      start_date: '2022-01-01',
      end_date: '2026-12-07',
      same_window: true,
      expense_ratio_pct: 0.09,
      metrics: makeMetrics({
        cagr: 0.1316,
        annualized_volatility: 0.174,
        dividend_yield: 0.0135,
        max_drawdown: -0.185,
        sharpe_ratio: 0.56,
      }),
    };

    render(
      <StrategyKpiStrip
        strategy={{
          key: 'bt-1',
          label: 'Kai Wealth',
          color: '#10b981',
          metrics: makeMetrics({
            cagr: 0.0989,
            dividend_yield: 0.0245,
            max_drawdown: -0.05,
            sharpe_ratio: 0.92,
          }),
          rebalanceCount: 7,
        }}
        referenceBenchmark={spyRef}
      />
    );

    // Strip header identifies the benchmark being compared against
    expect(screen.getByText(/vs S&P 500 \(SPY\)/i)).toBeInTheDocument();

    // Box 1: CAGR trails SPY by -3.27%
    expect(screen.getByText('+9.89%')).toBeInTheDocument();
    expect(screen.getByText('vs SPY +13.16%')).toBeInTheDocument();
    expect(screen.getByText('-3.27%')).toBeInTheDocument();

    // Box 2: Dividend Yield beats SPY by +1.10%
    expect(screen.getByText('Dividend Yield')).toBeInTheDocument();
    expect(screen.getByText('2.45%')).toBeInTheDocument();
    expect(screen.getByText('vs SPY 1.35%')).toBeInTheDocument();
    expect(screen.getByText('+1.10%')).toBeInTheDocument();

    // Box 3: Max Drawdown (-5.00% vs -18.50%) is +13.50% shallower than SPY
    expect(screen.getByText('Max Drawdown')).toBeInTheDocument();
    expect(screen.getByText('-5.00%')).toBeInTheDocument();
    expect(screen.getByText('vs SPY -18.50%')).toBeInTheDocument();
    expect(screen.getByText('+13.50%')).toBeInTheDocument();

    // Box 4: Sharpe Ratio (0.92 vs 0.56) beats SPY by +0.36
    expect(screen.getByText('Sharpe Ratio')).toBeInTheDocument();
    expect(screen.getByText('0.92')).toBeInTheDocument();
    expect(screen.getByText('vs SPY 0.56')).toBeInTheDocument();
    expect(screen.getByText('+0.36')).toBeInTheDocument();

    expect(screen.queryByText('Annualized Volatility')).not.toBeInTheDocument();
  });

  it('omits self-comparison rows when viewing the active benchmark itself', () => {
    render(
      <StrategyKpiStrip
        strategy={{
          key: 'VT',
          label: 'Global Stock Market',
          color: '#60a5fa',
          metrics: makeMetrics({ cagr: 0.1, dividend_yield: 0.018, max_drawdown: -0.2, sharpe_ratio: 0.75 }),
          rebalanceCount: null,
        }}
      />
    );

    expect(screen.getByText('Active Benchmark')).toBeInTheDocument();
    expect(screen.queryByText(/^vs /i)).not.toBeInTheDocument();
  });
});
