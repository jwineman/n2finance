import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { PortfolioResult } from '../types';
import { RebalanceHistory } from './RebalanceHistory';

function makePortfolio(withEvents = true): PortfolioResult {
  return {
    label: 'Kai Wealth',
    allocations: [
      { ticker: 'VTI', weight: 60 },
      { ticker: 'BND', weight: 40 },
    ],
    expense_ratio_pct: 0.03,
    metrics: {
      cagr: 0.1,
      annualized_volatility: 0.1,
      max_drawdown: -0.1,
      max_drawdown_peak_date: '2024-01-02',
      max_drawdown_trough_date: '2024-01-03',
      sharpe_ratio: 1.0,
      total_return: 0.2,
      final_value: 12000,
      best_day: 0.02,
      worst_day: -0.01,
    },
    ...(withEvents ? { strategies: ['Drift Band ±3%'] } : {}),
    rebalance_count: withEvents ? 1 : 0,
    rebalance_events: withEvents
      ? [
          {
            date: '2024-01-03',
            triggers: [{ kind: 'drift_band', ticker: 'VTI', drift_pct: 3.4 }],
            portfolio_value: 10500,
            weights_before: { VTI: 63.4, BND: 36.6 },
            weights_after: { VTI: 60, BND: 40 },
            trades: [
              { ticker: 'VTI', side: 'sell', shares: 3.57, dollar_amount: 357, price: 100 },
              { ticker: 'BND', side: 'buy', shares: 3.57, dollar_amount: 357, price: 100 },
            ],
          },
        ]
      : [],
  };
}

describe('RebalanceHistory', () => {
  it('starts expanded by default and collapses/expands when toggled', async () => {
    const user = userEvent.setup();
    render(<RebalanceHistory portfolio={makePortfolio(true)} />);

    const toggle = screen.getByRole('button', { name: /rebalance event log/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(toggle).toHaveTextContent('Kai Wealth');
    expect(toggle).toHaveTextContent('1 event');
    expect(screen.getByRole('table')).toBeInTheDocument();
    expect(screen.getByText('2024-01-03')).toBeInTheDocument();
    expect(screen.getByText(/sell vti/i)).toBeInTheDocument();
    expect(screen.getByText(/buy bnd/i)).toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('table')).not.toBeInTheDocument();
    expect(screen.queryByText('2024-01-03')).not.toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('table')).toBeInTheDocument();
  });

  it('shows the empty-state message by default and hides it when collapsed', async () => {
    const user = userEvent.setup();
    render(<RebalanceHistory portfolio={makePortfolio(false)} />);

    const toggle = screen.getByRole('button', { name: /rebalance event log/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(
      screen.getByText(/no rebalance trades were executed/i)
    ).toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      screen.queryByText(/no rebalance trades were executed/i)
    ).not.toBeInTheDocument();
  });

  it('renders multiple signal triggers without bogus 0.00% drift and displays CASH shifts on risk-off trend trades', () => {
    const trendPortfolio: PortfolioResult = {
      ...makePortfolio(true),
      label: 'Trend Following',
      strategies: ['Risk Parity 63d', 'Dual Trend 21/126'],
      rebalance_count: 1,
      rebalance_events: [
        {
          date: '2024-02-05',
          triggers: [
            { kind: 'signal', strategy: 'Risk Parity 63d' },
            { kind: 'signal', strategy: 'Dual Trend 21/126' },
          ],
          portfolio_value: 10200,
          weights_before: { VTI: 60, BND: 40 },
          weights_after: { VTI: 0, BND: 40, CASH: 60 },
          trades: [{ ticker: 'VTI', side: 'sell', shares: 61.2, dollar_amount: 6120, price: 100 }],
        },
      ],
    };

    render(<RebalanceHistory portfolio={trendPortfolio} />);

    expect(screen.getByText('Risk Parity 63d')).toBeInTheDocument();
    expect(screen.getByText('Dual Trend 21/126')).toBeInTheDocument();
    expect(screen.queryByText('0.00%')).not.toBeInTheDocument();
    expect(screen.getByText('CASH')).toBeInTheDocument();
    expect(screen.getByText('60%')).toBeInTheDocument();
  });

  it('does not render the Tax Estimate panel inside the log and uses passed taxSettings for per-event tax cells', () => {
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      rebalance_events: [
        {
          ...makePortfolio(true).rebalance_events[0],
          realized_gains: {
            fifo: { short_term: 1000, long_term: 2000 },
            hifo: { short_term: 0, long_term: 1000 },
          },
        },
      ],
    };

    render(
      <RebalanceHistory
        portfolio={portfolio}
        taxSettings={{ lotMethod: 'hifo', shortTermRatePct: 24, longTermRatePct: 20 }}
      />
    );

    // Tax Estimate controls live in the Data tab now, not inside RebalanceHistory
    expect(screen.queryByRole('group', { name: /tax lot method/i })).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/short-term tax rate/i)).not.toBeInTheDocument();
    // Per-event row uses HIFO ($1,000 LT * 20% = $200 tax)
    expect(screen.getByText('$200 tax')).toBeInTheDocument();
  });

  it('supports multi-select event pinning, strategy filtering, and Buy/Sell + ticker filtering', async () => {
    const user = userEvent.setup();
    const onToggleEvent = vi.fn();
    const onChangeFilter = vi.fn();
    const ev1 = {
      date: '2024-01-03',
      triggers: [{ kind: 'drift_band' as const, ticker: 'VTI', drift_pct: 3.4 }],
      portfolio_value: 10500,
      weights_before: { VTI: 63.4, BND: 36.6 },
      weights_after: { VTI: 60, BND: 40 },
      trades: [
        { ticker: 'VTI', side: 'sell' as const, shares: 3, dollar_amount: 300, price: 100 },
        { ticker: 'BND', side: 'buy' as const, shares: 3, dollar_amount: 300, price: 100 },
      ],
    };
    const ev2 = {
      date: '2024-02-05',
      triggers: [{ kind: 'signal' as const, strategy: 'Trend 21/126d Weekly' }],
      portfolio_value: 10200,
      weights_before: { VTI: 60, BND: 40 },
      weights_after: { VTI: 0, BND: 40, CASH: 60 },
      trades: [
        { ticker: 'VTI', side: 'sell' as const, shares: 60, dollar_amount: 6000, price: 100 },
      ],
    };
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      strategies: ['Drift Band ±3%', 'Trend 21/126d Weekly'],
      rebalance_count: 2,
      rebalance_events: [ev1, ev2],
    };

    const { rerender } = render(
      <RebalanceHistory
        portfolio={portfolio}
        selectedEventDates={[]}
        onToggleEvent={onToggleEvent}
        filter={{ strategy: null, tradeSide: 'all', ticker: null }}
        onChangeFilter={onChangeFilter}
      />
    );

    // Filter pills exist immediately without clicking Show
    const filterGroup = screen.getByRole('group', { name: /filter rebalance events by strategy/i });
    expect(within(filterGroup).getByRole('button', { name: /all \(2\)/i })).toHaveAttribute(
      'aria-pressed',
      'true'
    );

    // Click Trend filter pill
    await user.click(
      within(filterGroup).getByRole('button', { name: /trend 21\/126d weekly \(1\)/i })
    );
    expect(onChangeFilter).toHaveBeenLastCalledWith({
      strategy: 'Trend 21/126d Weekly',
      tradeSide: 'all',
      ticker: null,
    });

    // Click Sells trade side pill and select BND ticker
    const tradeSideGroup = screen.getByRole('group', {
      name: /filter rebalance events by trade side/i,
    });
    await user.click(within(tradeSideGroup).getByRole('button', { name: 'Sells' }));
    expect(onChangeFilter).toHaveBeenLastCalledWith({
      strategy: null,
      tradeSide: 'sell',
      ticker: null,
    });

    await user.selectOptions(
      screen.getByLabelText(/filter rebalance events by ticker/i),
      'BND'
    );
    expect(onChangeFilter).toHaveBeenLastCalledWith({
      strategy: null,
      tradeSide: 'all',
      ticker: 'BND',
    });

    // Re-render with both ev1 and ev2 pinned simultaneously -> both buttons have aria-pressed="true"
    rerender(
      <RebalanceHistory
        portfolio={portfolio}
        selectedEventDates={['2024-01-03', '2024-02-05']}
        onToggleEvent={onToggleEvent}
        filter={{ strategy: null, tradeSide: 'all', ticker: null }}
        onChangeFilter={onChangeFilter}
      />
    );
    const ev1Btn = screen.getByRole('button', { name: /2024-01-03/i });
    const ev2Btn = screen.getByRole('button', { name: /2024-02-05/i });
    expect(ev1Btn).toHaveAttribute('aria-pressed', 'true');
    expect(ev2Btn).toHaveAttribute('aria-pressed', 'true');
    await user.click(ev2Btn);
    expect(onToggleEvent).toHaveBeenLastCalledWith(ev2);
  });

  it('omits Vol Target and Risk Parity toggles from the strategy filter pills while keeping Trend and Drift', () => {
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      strategies: [
        'Risk Parity 63d Weekly',
        'Trend 21/126d Weekly',
        'Vol Target 15% 63d 2x Weekly Breadth',
      ],
      rebalance_count: 2,
      rebalance_events: [
        {
          date: '2024-01-03',
          triggers: [
            { kind: 'signal', strategy: 'Risk Parity 63d Weekly' },
            { kind: 'signal', strategy: 'Vol Target 15% 63d 2x Weekly Breadth' },
          ],
          portfolio_value: 10500,
          weights_before: { VTI: 60, BND: 40 },
          weights_after: { VTI: 70, BND: 50 },
        },
        {
          date: '2024-02-05',
          triggers: [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }],
          portfolio_value: 10200,
          weights_before: { VTI: 70, BND: 50 },
          weights_after: { VTI: 0, BND: 50, CASH: 50 },
        },
      ],
    };

    render(<RebalanceHistory portfolio={portfolio} />);

    const filterGroup = screen.getByRole('group', { name: /filter rebalance events by strategy/i });
    expect(within(filterGroup).getByRole('button', { name: /all \(2\)/i })).toBeInTheDocument();
    expect(
      within(filterGroup).getByRole('button', { name: /trend 21\/126d weekly \(1\)/i })
    ).toBeInTheDocument();
    expect(
      within(filterGroup).queryByRole('button', { name: /vol target/i })
    ).not.toBeInTheDocument();
    expect(
      within(filterGroup).queryByRole('button', { name: /risk parity/i })
    ).not.toBeInTheDocument();
  });
});
