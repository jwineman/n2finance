import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import type { CommonBacktestView, PerformanceMetrics } from '../types';
import { DrawdownChart } from './DrawdownChart';

function makeMetrics(): PerformanceMetrics {
  return {
    cagr: 0.1,
    annualized_volatility: 0.12,
    max_drawdown: -0.15,
    max_drawdown_peak_date: '2024-01-02',
    max_drawdown_trough_date: '2024-01-04',
    sharpe_ratio: 0.85,
    total_return: 0.25,
    final_value: 12500,
    best_day: 0.03,
    worst_day: -0.02,
  };
}

function makeView(): CommonBacktestView {
  return {
    start_date: '2024-01-02',
    end_date: '2024-01-04',
    years: 1,
    initial_capital: 10000,
    risk_free_rate_pct: 4.36,
    entries: [
      {
        kind: 'benchmark',
        ticker: 'VT',
        label: 'Global Stock Market',
        description: 'VT',
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        same_window: true,
        expense_ratio_pct: 0.06,
        metrics: makeMetrics(),
      },
    ],
    series: [
      {
        date: '2024-01-02',
        benchmarks: { VT: 10000 },
        benchmark_dds: { VT: 0 },
        rebalanced: false,
      },
      {
        date: '2024-01-03',
        benchmarks: { VT: 9700 },
        benchmark_dds: { VT: -0.03 },
        rebalanced: false,
      },
    ],
  };
}

describe('DrawdownChart', () => {
  it('starts collapsed by default and toggles open/closed when clicked', async () => {
    const user = userEvent.setup();
    render(<DrawdownChart data={makeView()} hidden={{ portfolio: true }} />);

    const toggle = screen.getByRole('button', { name: /drawdown \(underwater curve\)/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(document.getElementById('drawdown-chart-panel')).toBeNull();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(document.getElementById('drawdown-chart-panel')).toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(document.getElementById('drawdown-chart-panel')).toBeNull();
  });
});
