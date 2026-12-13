import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { Portfolio } from '../lib/portfolioStore';
import { portfolioKey, type Strategy } from '../lib/strategyStore';
import { PortfoliosPage } from './PortfoliosPage';

function makePortfolio(overrides: Partial<Portfolio> = {}): Portfolio {
  return {
    name: 'Portfolio B',
    slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    ...overrides,
  };
}

describe('PortfoliosPage', () => {
  it('creates pure base portfolios without strategies and disables Save when weights do not sum to 100%', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(() => ({ ok: true as const }));
    render(
      <PortfoliosPage
        portfolios={[]}
        onSavePortfolio={onSave}
        onDeletePortfolio={vi.fn()}
      />
    );

    const nameInput = screen.getByLabelText(/portfolio name/i);
    await user.type(nameInput, 'Kai Wealth');

    const saveBtn = screen.getByRole('button', { name: /save portfolio/i });
    expect(saveBtn).toBeEnabled();
    await user.click(saveBtn);

    expect(onSave).toHaveBeenCalledWith(
      {
        name: 'Kai Wealth',
        slices: [
          { kind: 'ticker', symbol: 'VTI', weight: 60 },
          { kind: 'ticker', symbol: 'VXUS', weight: 20 },
          { kind: 'ticker', symbol: 'BND', weight: 20 },
        ],
      },
      null
    );

    // Invalid weights disable Save Portfolio and explain why
    const weight1 = screen.getByLabelText('Weight 1');
    await user.clear(weight1);
    await user.type(weight1, '10');
    expect(screen.getByRole('button', { name: /save portfolio/i })).toBeDisabled();
    expect(screen.getByRole('tooltip')).toHaveTextContent(/weights must total 100%/i);
  });

  it('supports editing, deleting via X, and nesting saved portfolios as sub-portfolios', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(() => ({ ok: true as const }));
    const onDelete = vi.fn();
    const portfolios: Portfolio[] = [
      makePortfolio({ name: 'Portfolio B', slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }] }),
      makePortfolio({ name: 'Portfolio C', slices: [{ kind: 'ticker', symbol: 'GLDM', weight: 100 }] }),
    ];

    render(
      <PortfoliosPage
        portfolios={portfolios}
        onSavePortfolio={onSave}
        onDeletePortfolio={onDelete}
      />
    );

    // Edit Portfolio B
    await user.click(screen.getByRole('button', { name: 'Edit Portfolio B' }));
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('Portfolio B');
    await user.click(screen.getByRole('button', { name: /update portfolio/i }));
    expect(onSave).toHaveBeenLastCalledWith(
      {
        name: 'Portfolio B',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
      portfolioKey(portfolios[0])
    );

    // Delete Portfolio C via X
    await user.click(screen.getByRole('button', { name: /remove saved portfolio portfolio c/i }));
    expect(onDelete).toHaveBeenCalledWith(portfolios[1]);

    // Add a sub-portfolio slice
    await user.click(screen.getByRole('button', { name: /add sub-portfolio/i }));
    expect(screen.getByLabelText('Sub-portfolio 4')).toBeInTheDocument();
  });

  it('shows an inline error and preserves the form when saving a duplicate name with different allocations', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(() => ({
      ok: false as const,
      error: 'A portfolio named "Kai Wealth" already exists with different allocations. Choose a different name.',
    }));
    render(
      <PortfoliosPage
        portfolios={[makePortfolio({ name: 'Kai Wealth' })]}
        onSavePortfolio={onSave}
        onDeletePortfolio={vi.fn()}
      />
    );

    const nameInput = screen.getByLabelText(/portfolio name/i);
    await user.type(nameInput, 'Kai Wealth');
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    expect(screen.getByRole('alert')).toHaveTextContent(/already exists with different allocations/i);
    // Preserves entered name so user can edit it without re-typing holdings
    expect(nameInput).toHaveValue('Kai Wealth');
  });

  it('renders Saved Portfolios before Create Portfolio', () => {
    render(
      <PortfoliosPage
        portfolios={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );
    const headings = screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent ?? '');
    expect(headings[0]).toMatch(/saved portfolios/i);
    expect(headings[1]).toMatch(/create portfolio/i);
  });

  it('formats floating-point allocation weights cleanly and constrains the saved list column against overflow', async () => {
    const user = userEvent.setup();
    const blended = makePortfolio({
      name: 'blended',
      slices: [
        { kind: 'ticker', symbol: 'AVDV', weight: 9.600000000000001 },
        { kind: 'ticker', symbol: 'BTAL', weight: 3.3600000000000003 },
        { kind: 'ticker', symbol: 'SPMO', weight: 19.200000000000003 },
        { kind: 'ticker', symbol: 'TQQQ', weight: 1.4400000000000004 },
        { kind: 'ticker', symbol: 'DBMF', weight: 66.4 },
      ],
    });

    const { container } = render(
      <PortfoliosPage
        portfolios={[blended]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    expect(
      screen.getByText('66.4% DBMF · 19.2% SPMO · 9.6% AVDV · 3.36% BTAL · 1.44% TQQQ')
    ).toBeInTheDocument();
    expect(container.textContent).not.toContain('9.600000000000001');
    expect(container.textContent).not.toContain('1.4400000000000004');

    // Both grid columns must carry min-w-0 so long allocation strings cannot blow out the card width
    const savedHeading = screen.getByRole('heading', { name: /saved portfolios/i });
    const savedColumn = savedHeading.closest('div')?.parentElement;
    expect(savedColumn).toHaveClass('min-w-0');

    // Loading for edit should also strip float noise from weight inputs
    await user.click(screen.getByRole('button', { name: 'Edit blended' }));
    expect(screen.getByLabelText('Weight 1')).toHaveValue(9.6);
    expect(screen.getByLabelText('Weight 4')).toHaveValue(1.44);
  });

  it('allows attaching built-in native strategies when creating or editing a portfolio', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(() => ({ ok: true as const }));
    const rp = {
      kind: 'risk_parity' as const,
      name: 'Risk Parity 63d',
      vol_lookback_days: 63,
      check_frequency: 'weekly' as const,
    };
    const trend = {
      kind: 'trend_following' as const,
      name: 'Dual Trend 21/126',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly' as const,
      cash_ticker: null,
    };
    const strategies = [rp, trend];
    const existing = makePortfolio({
      name: 'Prometheus Full Trend',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      strategies: [rp],
    });

    render(
      <PortfoliosPage
        portfolios={[existing]}
        strategies={strategies}
        onSavePortfolio={onSave}
        onDeletePortfolio={vi.fn()}
      />
    );

    // Saved card renders built-in strategy badge
    expect(screen.getAllByText('Risk Parity 63d').length).toBeGreaterThanOrEqual(2);

    // Edit existing portfolio -> pre-selects built-in strategy and allows adding another
    await user.click(screen.getByRole('button', { name: 'Edit Prometheus Full Trend' }));
    const rpBtn = screen.getByRole('button', { name: 'Risk Parity 63d' });
    const trendBtn = screen.getByRole('button', { name: 'Dual Trend 21/126' });
    expect(rpBtn).toHaveAttribute('aria-pressed', 'true');
    expect(trendBtn).toHaveAttribute('aria-pressed', 'false');

    await user.click(trendBtn);
    await user.click(screen.getByRole('button', { name: /update portfolio/i }));

    expect(onSave).toHaveBeenCalledWith(
      {
        name: 'Prometheus Full Trend',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
        strategies: [rp, trend],
      },
      portfolioKey(existing)
    );
  });

  it('supports attaching distinct strategies directly to individual ticker slices and round-trips them on edit', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn(() => ({ ok: true as const }));
    const vtTrend = {
      kind: 'trend_following' as const,
      name: 'Trend 50/200d Monthly',
      fast_lookback_days: 50,
      slow_lookback_days: 200,
      check_frequency: 'monthly' as const,
      cash_ticker: null,
    };
    const gldmTrend = {
      kind: 'trend_following' as const,
      name: 'Trend 21/126d Weekly',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly' as const,
      cash_ticker: null,
    };
    const ibitTrend = {
      kind: 'trend_following' as const,
      name: 'Trend 10/50d Daily',
      fast_lookback_days: 10,
      slow_lookback_days: 50,
      check_frequency: 'daily' as const,
      cash_ticker: null,
    };
    const strategies = [vtTrend, gldmTrend, ibitTrend];

    const existingMultiTf: Portfolio = {
      name: 'Multi-TF Trend',
      slices: [
        {
          kind: 'portfolio',
          weight: 60,
          portfolio: {
            name: 'VT',
            slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
            strategies: [vtTrend],
          },
        },
        {
          kind: 'portfolio',
          weight: 30,
          portfolio: {
            name: 'GLDM',
            slices: [{ kind: 'ticker', symbol: 'GLDM', weight: 100 }],
            strategies: [gldmTrend],
          },
        },
        {
          kind: 'portfolio',
          weight: 10,
          portfolio: {
            name: 'IBIT',
            slices: [{ kind: 'ticker', symbol: 'IBIT', weight: 100 }],
            strategies: [ibitTrend],
          },
        },
      ],
    };

    render(
      <PortfoliosPage
        portfolios={[existingMultiTf]}
        strategies={strategies}
        onSavePortfolio={onSave}
        onDeletePortfolio={vi.fn()}
      />
    );

    // Saved card surfaces slice-level strategy badges cleanly
    expect(screen.getByText('VT: Trend 50/200d Monthly')).toBeInTheDocument();
    expect(screen.getByText('GLDM: Trend 21/126d Weekly')).toBeInTheDocument();
    expect(screen.getByText('IBIT: Trend 10/50d Daily')).toBeInTheDocument();

    // Edit loads inline 1-ticker sleeves back as ticker rows with their per-slice strategies
    await user.click(screen.getByRole('button', { name: 'Edit Multi-TF Trend' }));
    expect(screen.getByLabelText('Ticker 1')).toHaveValue('VT');
    expect(screen.getByLabelText('Ticker 2')).toHaveValue('GLDM');
    expect(screen.getByLabelText('Ticker 3')).toHaveValue('IBIT');

    // Open IBIT slice strategy picker, swap its strategy, and save
    await user.click(screen.getByRole('button', { name: /slice strategies for ibit/i }));
    const ibitPicker = screen.getByRole('group', { name: /strategies for ibit/i });
    expect(ibitPicker).toBeInTheDocument();
    await user.click(
      Array.from(ibitPicker.querySelectorAll('button')).find(
        (b) => b.textContent?.includes('Trend 10/50d Daily')
      )!
    );
    await user.click(
      Array.from(ibitPicker.querySelectorAll('button')).find(
        (b) => b.textContent?.includes('Trend 21/126d Weekly')
      )!
    );

    await user.click(screen.getByRole('button', { name: /update portfolio/i }));

    expect(onSave).toHaveBeenLastCalledWith(
      {
        name: 'Multi-TF Trend',
        slices: [
          {
            kind: 'portfolio',
            weight: 60,
            portfolio: {
              name: 'VT',
              slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
              strategies: [vtTrend],
            },
          },
          {
            kind: 'portfolio',
            weight: 30,
            portfolio: {
              name: 'GLDM',
              slices: [{ kind: 'ticker', symbol: 'GLDM', weight: 100 }],
              strategies: [gldmTrend],
            },
          },
          {
            kind: 'portfolio',
            weight: 10,
            portfolio: {
              name: 'IBIT',
              slices: [{ kind: 'ticker', symbol: 'IBIT', weight: 100 }],
              strategies: [gldmTrend],
            },
          },
        ],
      },
      portfolioKey(existingMultiTf)
    );
  });

  it('exits edit mode via the close (X) icon button', async () => {
    const user = userEvent.setup();
    const existing = makePortfolio({
      name: 'Core Mix',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    });

    render(
      <PortfoliosPage
        portfolios={[existing]}
        strategies={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: 'Edit Core Mix' }));
    expect(screen.getByRole('heading', { name: /edit portfolio/i })).toBeInTheDocument();
    expect(screen.queryByText(/cancel edit/i)).not.toBeInTheDocument();

    const closeBtn = screen.getByRole('button', { name: /cancel editing portfolio/i });
    await user.click(closeBtn);

    expect(screen.getByRole('heading', { name: /create portfolio/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /cancel editing portfolio/i })).not.toBeInTheDocument();
  });

  it('exits edit mode and resets the form when clicking the header Create Portfolio button', async () => {
    const user = userEvent.setup();
    const existing = makePortfolio({
      name: 'Core Mix',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    });

    render(
      <PortfoliosPage
        portfolios={[existing]}
        strategies={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: 'Edit Core Mix' }));
    expect(screen.getByRole('heading', { name: /edit portfolio/i })).toBeInTheDocument();
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('Core Mix');
    expect(screen.getByLabelText('Ticker 1')).toHaveValue('SPY');

    await user.click(screen.getByRole('button', { name: /^create portfolio$/i }));

    expect(screen.getByRole('heading', { name: /create portfolio/i })).toBeInTheDocument();
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('');
    expect(screen.getByLabelText('Ticker 1')).toHaveValue('VTI');
  });

  it('keeps deleted strategies visible and toggleable when editing a portfolio that still uses them', async () => {
    const user = userEvent.setup();
    const deletedBuiltIn = {
      kind: 'drift_band_rebalance' as const,
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const existing = makePortfolio({
      name: 'Legacy Drift Mix',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      strategies: [deletedBuiltIn],
    });

    render(
      <PortfoliosPage
        portfolios={[existing]}
        strategies={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: 'Edit Legacy Drift Mix' }));
    const chip = screen.getByRole('button', { name: 'Drift Band ±3%' });
    expect(chip).toHaveAttribute('aria-pressed', 'true');

    // Toggling off an unsaved built-in strategy keeps it visible so it can be re-enabled before saving
    await user.click(chip);
    const unpressedChip = screen.getByRole('button', { name: 'Drift Band ±3%' });
    expect(unpressedChip).toHaveAttribute('aria-pressed', 'false');

    await user.click(unpressedChip);
    expect(screen.getByRole('button', { name: 'Drift Band ±3%' })).toHaveAttribute(
      'aria-pressed',
      'true'
    );
  });

  it('keeps unsaved slice strategies visible and re-selectable after removing them during an edit session', async () => {
    const user = userEvent.setup();
    const deletedSliceStrat: Strategy = {
      kind: 'trend_following',
      name: 'Trend 21/126d Weekly',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly',
      cash_ticker: null,
    };
    const existing: Portfolio = {
      name: 'Legacy Slice Trend',
      slices: [
        {
          kind: 'portfolio',
          weight: 100,
          portfolio: {
            name: 'SPY',
            slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
            strategies: [deletedSliceStrat],
          },
        },
      ],
    };

    render(
      <PortfoliosPage
        portfolios={[existing]}
        strategies={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    await user.click(screen.getByRole('button', { name: 'Edit Legacy Slice Trend' }));
    await user.click(screen.getByRole('button', { name: /remove trend 21\/126d weekly from spy/i }));

    // Picker trigger remains available and still offers the removed unsaved strategy in this edit session
    await user.click(screen.getByRole('button', { name: /slice strategies for spy/i }));
    const spyPicker = screen.getByRole('group', { name: /strategies for spy/i });
    const stratBtn = within(spyPicker).getByRole('button', { name: 'Trend 21/126d Weekly' });
    expect(stratBtn).toHaveAttribute('aria-pressed', 'false');
  });

  it('disables Delete on portfolios used as sub-portfolios by another portfolio while still allowing Edit', async () => {
    const user = userEvent.setup();
    const child = makePortfolio({
      name: 'Core Sleeve',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    });
    const parent = makePortfolio({
      name: 'Blended 80/20',
      slices: [
        { kind: 'portfolio', portfolio: child, weight: 80 },
        { kind: 'ticker', symbol: 'BND', weight: 20 },
      ],
    });

    render(
      <PortfoliosPage
        portfolios={[child, parent]}
        strategies={[]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    const deleteChildBtn = screen.getByRole('button', {
      name: /remove saved portfolio core sleeve/i,
    });
    expect(deleteChildBtn).toBeDisabled();
    expect(deleteChildBtn).toHaveAttribute('title', expect.stringContaining('Blended 80/20'));
    expect(screen.getByText(/used by: blended 80\/20/i)).toBeInTheDocument();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /cannot delete — used by blended 80\/20/i.test(el.textContent ?? ''))
    ).toBe(true);

    // Parent portfolio is not nested anywhere, so it can be deleted
    const deleteParentBtn = screen.getByRole('button', {
      name: /remove saved portfolio blended 80\/20/i,
    });
    expect(deleteParentBtn).toBeEnabled();

    // Child sleeve can still be edited; with only 1 holding row, its disabled Remove button explains why
    await user.click(screen.getByRole('button', { name: 'Edit Core Sleeve' }));
    expect(screen.getByRole('heading', { name: /edit portfolio/i })).toBeInTheDocument();
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('Core Sleeve');
    expect(screen.getByRole('button', { name: /remove ticker/i })).toBeDisabled();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /at least one holding/i.test(el.textContent ?? ''))
    ).toBe(true);
  });

  it('displays nested sub-portfolio built-in strategies on saved blended portfolio cards', () => {
    const trend: Strategy = {
      kind: 'trend_following',
      name: 'Trend 21/126d Weekly',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly',
      cash_ticker: null,
    };
    const drift: Strategy = {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const kiss: Portfolio = {
      name: 'KISS',
      slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
      strategies: [trend],
    };
    const blend: Portfolio = {
      name: 'Blend 80/20',
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 80 },
        { kind: 'portfolio', portfolio: kiss, weight: 20 },
      ],
      strategies: [drift],
    };

    render(
      <PortfoliosPage
        portfolios={[kiss, blend]}
        strategies={[trend, drift]}
        onSavePortfolio={vi.fn(() => ({ ok: true as const }))}
        onDeletePortfolio={vi.fn()}
      />
    );

    expect(screen.getByText('KISS: Trend 21/126d Weekly')).toBeInTheDocument();
  });
});
