import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import type { PortfolioResult } from '../types';
import { TaxEstimateCard } from './TaxEstimateCard';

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
          },
        ]
      : [],
  };
}

describe('TaxEstimateCard', () => {
  it('defaults to 32% ST / 15% LT with FIFO and recalculates total tax burden when toggling HIFO or changing rates', async () => {
    const user = userEvent.setup();
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      realized_gains: [
        {
          date: '2024-01-03',
          fifo: { short_term: 1000, long_term: 2000 },
          hifo: { short_term: 0, long_term: 1000 },
        },
      ],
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

    render(<TaxEstimateCard portfolio={portfolio} />);

    const card = screen.getByRole('region', { name: /tax estimate/i });
    expect(card).toHaveTextContent('Kai Wealth');
    // Default FIFO tax burden: 1000*32% + 2000*15% = $620
    expect(card).toHaveTextContent('Est. Tax: $620');

    const stInput = screen.getByLabelText(/short-term tax rate/i);
    const ltInput = screen.getByLabelText(/long-term tax rate/i);
    expect(stInput).toHaveValue(32);
    expect(ltInput).toHaveValue(15);

    // Switching to HIFO recomputes immediately: 0*32% + 1000*15% = $150
    const hifoBtn = screen.getByRole('button', { name: 'HIFO' });
    await user.click(hifoBtn);
    expect(hifoBtn).toHaveAttribute('aria-pressed', 'true');
    expect(card).toHaveTextContent('Est. Tax: $150');

    // Editing long-term rate to 20% updates immediately: 1000*20% = $200
    await user.clear(ltInput);
    await user.type(ltInput, '20');
    expect(card).toHaveTextContent('Est. Tax: $200');
  });

  it('recalculates exact short-term and long-term taxes across multiple events when editing both ST and LT rates and switching FIFO/HIFO', async () => {
    const user = userEvent.setup();
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      rebalance_count: 2,
      realized_gains: [
        {
          date: '2023-06-01',
          fifo: { short_term: 2000, long_term: 0 },
          hifo: { short_term: 500, long_term: 0 },
        },
        {
          date: '2024-06-03',
          fifo: { short_term: -500, long_term: 4000 },
          hifo: { short_term: -500, long_term: 2000 },
        },
      ],
      rebalance_events: [
        {
          ...makePortfolio(true).rebalance_events[0],
          date: '2023-06-01',
          realized_gains: {
            fifo: { short_term: 2000, long_term: 0 },
            hifo: { short_term: 500, long_term: 0 },
          },
        },
        {
          ...makePortfolio(true).rebalance_events[0],
          date: '2024-06-03',
          realized_gains: {
            fifo: { short_term: -500, long_term: 4000 },
            hifo: { short_term: -500, long_term: 2000 },
          },
        },
      ],
    };

    render(<TaxEstimateCard portfolio={portfolio} />);

    // FIFO totals: ST = +2000 - 500 = +1500, LT = +4000 -> 1500*0.32 + 4000*0.15 = $1,080
    const card = screen.getByRole('region', { name: /tax estimate/i });
    expect(card).toHaveTextContent('Est. Tax: $1,080');

    const stInput = screen.getByLabelText(/short-term tax rate/i);
    const ltInput = screen.getByLabelText(/long-term tax rate/i);

    // Change ST rate from 32% -> 24%: 1500*0.24 + 4000*0.15 = 360 + 600 = $960
    await user.clear(stInput);
    await user.type(stInput, '24');
    expect(card).toHaveTextContent('Est. Tax: $960');

    // Change LT rate from 15% -> 20%: 1500*0.24 + 4000*0.20 = 360 + 800 = $1,160
    await user.clear(ltInput);
    await user.type(ltInput, '20');
    expect(card).toHaveTextContent('Est. Tax: $1,160');

    // Switch to HIFO: ST = +500 - 500 = 0, LT = +2000 -> 0*0.24 + 2000*0.20 = $400
    await user.click(screen.getByRole('button', { name: 'HIFO' }));
    expect(card).toHaveTextContent('Est. Tax: $400');
  });

  it('shows a clear zero-tax state for Buy & Hold portfolios without realized sales', () => {
    render(<TaxEstimateCard portfolio={makePortfolio(false)} />);

    const card = screen.getByRole('region', { name: /tax estimate/i });
    expect(card).toHaveTextContent(/no taxable rebalance or withdrawal sales/i);
  });

  it('displays actual annual taxes deducted when Tax Drag strategy summary is present', () => {
    const portfolio: PortfolioResult = {
      ...makePortfolio(false),
      tax_drag_summary: {
        total_tax_paid: 1450,
        short_term_tax_paid: 800,
        long_term_tax_paid: 450,
        dividend_tax_paid: 200,
        tax_payments: 3,
        remaining_st_loss_carryforward: -350,
        remaining_lt_loss_carryforward: 0,
      },
    };

    render(<TaxEstimateCard portfolio={portfolio} />);

    const card = screen.getByRole('region', { name: /tax estimate/i });
    expect(card).toHaveTextContent(/after-tax drag active/i);
    expect(card).toHaveTextContent('$1,450');
    expect(card).toHaveTextContent(/3 tax years/i);
    expect(card).toHaveTextContent('$800');
    expect(card).toHaveTextContent('$450');
    expect(card).toHaveTextContent('$200');
    expect(card).toHaveTextContent('$350');
  });

  it('shows annualized tax per year in parentheses when years is provided', () => {
    const portfolio: PortfolioResult = {
      ...makePortfolio(true),
      realized_gains: [
        {
          date: '2024-06-03',
          fifo: { short_term: 1000, long_term: 2000 }, // 1000*0.32 + 2000*0.15 = $620 over 4 yrs -> $155/yr
          hifo: { short_term: 500, long_term: 1000 },
        },
      ],
    };

    render(<TaxEstimateCard portfolio={portfolio} years={4} />);

    const card = screen.getByRole('region', { name: /tax estimate/i });
    expect(card).toHaveTextContent('Est. Tax: $620 ($155/yr)');
    expect(card).toHaveTextContent(/\$155\/yr · 20\.7% eff\./i);
  });
});
