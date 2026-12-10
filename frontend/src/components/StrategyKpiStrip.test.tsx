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
  it('displays the reference benchmark actual CAGR rather than the CAGR spread', () => {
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
        sharpe_ratio: 0.56,
      }),
    };

    render(
      <StrategyKpiStrip
        strategy={{
          key: 'bt-1',
          label: 'Kai Wealth',
          color: '#10b981',
          metrics: makeMetrics({ cagr: 0.0989, dividend_yield: 0.0245 }),
          rebalanceCount: 7,
        }}
        referenceBenchmark={spyRef}
        referenceLabel="S&P 500"
      />
    );

    expect(screen.getByText('+9.89%')).toBeInTheDocument();
    expect(screen.getByText('S&P 500 +13.16%')).toBeInTheDocument();
    expect(screen.queryByText(/−3\.27%|-3\.27%/)).not.toBeInTheDocument();

    expect(screen.getByText('Dividend Yield')).toBeInTheDocument();
    expect(screen.getByText('2.45%')).toBeInTheDocument();
    expect(screen.getByText('S&P 500 1.35%')).toBeInTheDocument();
    expect(screen.queryByText('Annualized Volatility')).not.toBeInTheDocument();
  });
});
