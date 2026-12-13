import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { MetricsTable } from './MetricsTable';
import type { CommonBacktestView, PerformanceMetrics } from '../types';

function makeMetrics(overrides: Partial<PerformanceMetrics> = {}): PerformanceMetrics {
  return {
    cagr: 0.12,
    annualized_volatility: 0.15,
    max_drawdown: -0.2,
    max_drawdown_peak_date: '2022-03-29',
    max_drawdown_trough_date: '2022-10-12',
    sharpe_ratio: 0.8,
    total_return: 0.72,
    final_value: 17200,
    best_day: 0.04,
    worst_day: -0.04,
    ...overrides,
  };
}

function makeView(): CommonBacktestView {
  return {
    start_date: '2022-02-22',
    end_date: '2026-12-04',
    years: 4.78,
    initial_capital: 10000,
    risk_free_rate_pct: 0,
    entries: [
      {
        kind: 'backtest',
        ticker: 'BOGLE',
        label: 'Bogle 3-Fund',
        description: '60/20/20 VTI/VXUS/BND · ±3% drift rebalance',
        start_date: '2022-02-22',
        end_date: '2026-12-04',
        same_window: true,
        expense_ratio_pct: 0.034,
        allocations: [],
        rebalance_count: 0,
        rebalance_events: [],
        color: '#10b981',
        metrics: makeMetrics({ cagr: 0.10, sharpe_ratio: 0.75 }),
      },
      {
        kind: 'benchmark',
        ticker: 'RAZOR_SHARPE',
        label: 'Razor Sharpe',
        description: 'Multi-factor sleeve',
        start_date: '2022-02-22',
        end_date: '2026-12-04',
        same_window: true,
        expense_ratio_pct: 0.497,
        metrics: makeMetrics({ cagr: 0.15, sharpe_ratio: 1.15 }),
      },
      {
        kind: 'benchmark',
        ticker: 'VT',
        label: 'Global Stock Market',
        description: 'Vanguard Total World Stock ETF',
        start_date: '2022-02-22',
        end_date: '2026-12-04',
        same_window: true,
        expense_ratio_pct: 0.06,
        metrics: makeMetrics({ cagr: 0.11, sharpe_ratio: 0.82 }),
      },
      {
        kind: 'benchmark',
        ticker: 'UNKNOWN_ETF',
        label: 'Unknown Fee Fund',
        description: 'Unlisted ETF',
        start_date: '2022-02-22',
        end_date: '2026-12-04',
        same_window: true,
        expense_ratio_pct: null,
        metrics: makeMetrics({ cagr: 0.09, sharpe_ratio: 0.6 }),
      },
    ],
    series: [],
  };
}

describe('MetricsTable', () => {
  it('filters out hidden series and highlights the lowest visible expense ratio', () => {
    render(
      <MetricsTable
        data={makeView()}
        hidden={{ BOGLE: true }}
        selectedKey="RAZOR_SHARPE"
        onSelect={vi.fn()}
      />
    );

    expect(screen.queryByText('Bogle 3-Fund')).not.toBeInTheDocument();
    expect(screen.queryByText(/best in column highlighted/i)).not.toBeInTheDocument();
    expect(screen.getByText('Razor Sharpe')).toBeInTheDocument();
    expect(screen.getByText('Global Stock Market')).toBeInTheDocument();

    // VT (0.06%) is the lowest visible fee while portfolio (0.03%) is hidden
    const vtFee = screen.getByText('0.06%');
    expect(vtFee.className).toContain('text-emerald-400');

    const rsFee = screen.getByText('0.50%');
    expect(rsFee.className).not.toContain('text-emerald-400');

    // Unknown ETF renders an em dash
    expect(screen.getByText('—')).toBeInTheDocument();
  });

  it('sorts Expense Ratio ascending first (keeping null last) and toggles descending', async () => {
    const user = userEvent.setup();
    render(
      <MetricsTable
        data={makeView()}
        hidden={{}}
        selectedKey="RAZOR_SHARPE"
        onSelect={vi.fn()}
      />
    );

    const erHeaderButton = screen.getByRole('button', { name: /expense ratio/i });
    await user.click(erHeaderButton);

    const getRowOrder = () =>
      screen
        .getAllByRole('row')
        .slice(1) // skip header row
        .map((row) => within(row).getAllByRole('cell')[0].textContent ?? '');

    const ascRows = getRowOrder();
    expect(ascRows[0]).toContain('Bogle 3-Fund');
    expect(ascRows[1]).toContain('Global Stock Market');
    expect(ascRows[2]).toContain('Razor Sharpe');
    expect(ascRows[3]).toContain('Unknown Fee Fund');

    // Second click sorts descending while keeping unknown (null) at the bottom
    await user.click(erHeaderButton);
    const descRows = getRowOrder();
    expect(descRows[0]).toContain('Razor Sharpe');
    expect(descRows[1]).toContain('Global Stock Market');
    expect(descRows[2]).toContain('Bogle 3-Fund');
    expect(descRows[3]).toContain('Unknown Fee Fund');
  });

  it('notifies parent when a strategy row is clicked', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    render(
      <MetricsTable
        data={makeView()}
        hidden={{ BOGLE: true }}
        selectedKey="RAZOR_SHARPE"
        onSelect={onSelect}
      />
    );

    await user.click(screen.getByText('Global Stock Market'));
    expect(onSelect).toHaveBeenCalledWith('VT');
  });

  it('renders a helpful prompt when no strategies are selected', () => {
    render(
      <MetricsTable
        data={makeView()}
        hidden={{ BOGLE: true, RAZOR_SHARPE: true, VT: true, UNKNOWN_ETF: true }}
        selectedKey="VT"
        onSelect={vi.fn()}
      />
    );

    expect(
      screen.getByText(/enable at least one strategy on the chart tab to compare growth of \$10,000/i)
    ).toBeInTheDocument();
  });

  it('sorts visible rows by Sharpe Ratio descending by default', () => {
    render(
      <MetricsTable
        data={makeView()}
        hidden={{}}
        selectedKey="RAZOR_SHARPE"
        onSelect={vi.fn()}
      />
    );

    const rowOrder = screen
      .getAllByRole('row')
      .slice(1)
      .map((row) => within(row).getAllByRole('cell')[0].textContent ?? '');

    // Razor Sharpe (1.15) > Global Stock Market (0.82) > Bogle 3-Fund (0.75) > Unknown Fee Fund (0.60)
    expect(rowOrder[0]).toContain('Razor Sharpe');
    expect(rowOrder[1]).toContain('Global Stock Market');
    expect(rowOrder[2]).toContain('Bogle 3-Fund');
    expect(rowOrder[3]).toContain('Unknown Fee Fund');
  });

  it('displays Dividend Yield column, highlights the highest visible yield, and sorts descending then ascending', async () => {
    const user = userEvent.setup();
    const view = makeView();
    view.entries[0].metrics = makeMetrics({ cagr: 0.1, sharpe_ratio: 0.75, dividend_yield: 0.0185 });
    view.entries[1].metrics = makeMetrics({ cagr: 0.15, sharpe_ratio: 1.15, dividend_yield: 0.009 });
    view.entries[2].metrics = makeMetrics({ cagr: 0.11, sharpe_ratio: 0.82, dividend_yield: 0.0245 });
    view.entries[3].metrics = makeMetrics({ cagr: 0.09, sharpe_ratio: 0.6 }); // omitted -> 0.00%

    render(
      <MetricsTable
        data={view}
        hidden={{}}
        selectedKey="RAZOR_SHARPE"
        onSelect={vi.fn()}
      />
    );

    // Highest visible dividend yield (VT 2.45%) is highlighted; others are not
    const vtDiv = screen.getByText('2.45%');
    expect(vtDiv.className).toContain('text-emerald-400');
    const bogleDiv = screen.getByText('1.85%');
    expect(bogleDiv.className).not.toContain('text-emerald-400');
    expect(screen.getByText('0.90%')).toBeInTheDocument();
    expect(screen.getByText('0.00%')).toBeInTheDocument();

    // Clicking Dividend Yield sorts descending first, then ascending
    const divHeaderButton = screen.getByRole('button', { name: /dividend yield/i });
    await user.click(divHeaderButton);

    const getRowOrder = () =>
      screen
        .getAllByRole('row')
        .slice(1)
        .map((row) => within(row).getAllByRole('cell')[0].textContent ?? '');

    expect(getRowOrder()).toEqual([
      expect.stringContaining('Global Stock Market'),
      expect.stringContaining('Bogle 3-Fund'),
      expect.stringContaining('Razor Sharpe'),
      expect.stringContaining('Unknown Fee Fund'),
    ]);

    await user.click(divHeaderButton);
    expect(getRowOrder()).toEqual([
      expect.stringContaining('Unknown Fee Fund'),
      expect.stringContaining('Razor Sharpe'),
      expect.stringContaining('Bogle 3-Fund'),
      expect.stringContaining('Global Stock Market'),
    ]);
  });
});
