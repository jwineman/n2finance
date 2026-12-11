import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { Strategy } from '../types';
import { StrategyEditor } from './StrategyEditor';

describe('StrategyEditor deterministic strategy names', () => {
  it('loads cleanly with blank numeric inputs and no error even when starter examples are already saved', () => {
    const existing: Strategy[] = [
      { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
      {
        kind: 'risk_parity',
        name: 'Risk Parity 63d Weekly',
        vol_lookback_days: 63,
        check_frequency: 'weekly',
      },
      {
        kind: 'trend_following',
        name: 'Trend 21/126d Weekly',
        fast_lookback_days: 21,
        slow_lookback_days: 126,
        check_frequency: 'weekly',
        cash_ticker: null,
      },
      {
        kind: 'volatility_targeting',
        name: 'Vol Target 15% 63d Weekly Breadth',
        target_vol_pct: 15,
        vol_lookback_days: 63,
        target_mode: 'breadth_scaled',
        check_frequency: 'weekly',
      },
    ];

    render(<StrategyEditor strategies={existing} onSaveStrategy={vi.fn()} />);

    const thresholdInput = screen.getByLabelText(/drift threshold/i);
    expect(thresholdInput).toHaveValue(null);
    expect(thresholdInput).toHaveAttribute('placeholder', '3');
    // Name defaults to the preview based on placeholder value (Drift Band ±3%)
    expect(screen.getAllByText('Drift Band ±3%')).toHaveLength(2);
    // No amber error paragraph on initial load, but disabled Save explains why via tooltip
    expect(screen.queryByText(/already saved/i, { selector: 'p' })).not.toBeInTheDocument();
    expect(screen.queryByText(/must be between/i)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /save strategy/i })).toBeDisabled();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /drift band ±3% is already saved/i.test(el.textContent ?? ''))
    ).toBe(true);
  });

  it('generates deterministic names without a free-text name input for Drift Band and Time-Based Rebalance', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();

    render(<StrategyEditor strategies={[]} onSaveStrategy={onSave} />);

    // No editable Strategy Name text input
    expect(screen.queryByRole('textbox', { name: /strategy name/i })).not.toBeInTheDocument();

    // Enter Drift Band ±3%
    await user.type(screen.getByLabelText(/drift threshold/i), '3');
    expect(screen.getByText('Drift Band ±3%')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    });

    // Switch to Time-Based -> Quarterly => "Rebalance Quarterly"
    await user.click(screen.getByRole('button', { name: /time-based/i }));
    await user.selectOptions(screen.getByLabelText(/rebalance cadence/i), 'quarterly');
    expect(screen.getByText('Rebalance Quarterly')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'time_based_rebalance',
      name: 'Rebalance Quarterly',
      schedule: { mode: 'calendar', cadence: 'quarterly' },
    });
  });

  it('does not allow editing strategies and disables Delete when a strategy is used by a portfolio', async () => {
    const user = userEvent.setup();
    const onDelete = vi.fn();
    const drift: Strategy = {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const dca: Strategy = {
      kind: 'dca',
      name: 'DCA +$100 Weekly',
      direction: 'contribute',
      amount: 100,
      frequency: 'weekly',
    };
    const portfolios = [
      {
        name: 'Slow & Steady',
        slices: [{ kind: 'ticker' as const, symbol: 'SPY', weight: 100 }],
        strategies: [drift],
      },
    ];

    render(
      <StrategyEditor
        strategies={[drift, dca]}
        portfolios={portfolios}
        onSaveStrategy={vi.fn()}
        onDeleteStrategy={onDelete}
      />
    );

    // Deterministic strategies cannot be edited
    expect(screen.queryByRole('button', { name: /edit drift band ±3%/i })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /edit dca/i })).not.toBeInTheDocument();

    // Strategy used by a portfolio cannot be deleted and visibly explains why
    const driftDeleteBtn = screen.getByRole('button', { name: /delete drift band ±3%/i });
    expect(driftDeleteBtn).toBeDisabled();
    expect(driftDeleteBtn).toHaveAttribute('title', expect.stringContaining('Slow & Steady'));
    expect(screen.getByText(/used by: slow & steady/i)).toBeInTheDocument();
    expect(
      screen.getAllByRole('tooltip').some((el) => /cannot delete — used by slow & steady/i.test(el.textContent ?? ''))
    ).toBe(true);

    // Unused strategy can be deleted
    const dcaDeleteBtn = screen.getByRole('button', { name: /delete dca \+\$100 weekly/i });
    expect(dcaDeleteBtn).toBeEnabled();
    await user.click(dcaDeleteBtn);
    expect(onDelete).toHaveBeenCalledWith('dca:contribute:100:weekly');
  });

  it('shows Already Saved only after entering parameters matching an existing strategy, then re-enables Save once changed', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();
    const existing: Strategy[] = [
      {
        kind: 'drift_band_rebalance',
        name: 'Drift Band ±3%',
        threshold_pct: 3,
      },
    ];

    render(<StrategyEditor strategies={existing} onSaveStrategy={onSave} />);

    // Initial load has no inline amber duplicate banner, while the disabled Save button tooltip explains why
    expect(screen.queryByText(/already saved/i, { selector: 'p' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /save strategy/i })).toBeDisabled();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /drift band ±3% is already saved/i.test(el.textContent ?? ''))
    ).toBe(true);

    // Typing 3 matches existing Drift Band ±3% -> disabled "Already Saved" state with clear note
    const thresholdInput = screen.getByLabelText(/drift threshold/i);
    await user.type(thresholdInput, '3');
    const saveBtn = screen.getByRole('button', { name: /already saved/i });
    expect(saveBtn).toBeDisabled();
    expect(screen.getByText(/already saved/i, { selector: 'p' })).toBeInTheDocument();

    // Changing threshold to 5% re-enables Save Strategy
    await user.clear(thresholdInput);
    await user.type(thresholdInput, '5');

    const activeSaveBtn = screen.getByRole('button', { name: /save strategy/i });
    expect(activeSaveBtn).toBeEnabled();
    await user.click(activeSaveBtn);
    expect(onSave).toHaveBeenCalledWith({
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±5%',
      threshold_pct: 5,
    });
  });

  it('resets the form when clicking the header Create Strategy button', async () => {
    const user = userEvent.setup();
    render(<StrategyEditor strategies={[]} onSaveStrategy={vi.fn()} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'trend_following');
    await user.type(screen.getByLabelText(/fast lookback/i), '50');
    expect(screen.getByLabelText(/fast lookback/i)).toHaveValue(50);

    await user.click(screen.getByRole('button', { name: /^create strategy$/i }));

    expect(screen.getByLabelText(/strategy type/i)).toHaveValue('rebalance');
    expect(screen.getByLabelText(/drift threshold/i)).toHaveValue(null);
  });

  it('starts blank without validation or duplicate warnings across strategy types and during partial entry', async () => {
    const user = userEvent.setup();
    render(<StrategyEditor strategies={[]} onSaveStrategy={vi.fn()} />);

    const typeSelect = screen.getByLabelText(/strategy type/i);
    expect(typeSelect).toHaveValue('rebalance');

    await user.selectOptions(typeSelect, 'trend_following');
    const fastInput = screen.getByLabelText(/fast lookback/i);
    const slowInput = screen.getByLabelText(/slow lookback/i);
    expect(fastInput).toHaveValue(null);
    expect(slowInput).toHaveValue(null);
    expect(screen.queryByText(/fast lookback must be positive/i)).not.toBeInTheDocument();

    // Typing only Fast Lookback should not trigger an error while Slow Lookback is still blank
    await user.type(fastInput, '21');
    expect(screen.queryByText(/fast lookback must be positive/i)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /save strategy/i })).toBeDisabled();

    // Typing an invalid Slow Lookback (<= Fast) should show the inline validation message
    await user.type(slowInput, '10');
    expect(screen.getByText(/fast lookback must be positive/i)).toBeInTheDocument();
  });

  it('toggles between Water-Fill (Default) and DRIP dividend strategies and disables duplicates independently', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();
    const { rerender } = render(<StrategyEditor strategies={[]} onSaveStrategy={onSave} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'dividend_reinvestment');
    expect(screen.getByText('Dividend Reinvestment (Water-Fill)')).toBeInTheDocument();
    expect(screen.getByText(/water-fills cash dividends into underweight slices/i)).toBeInTheDocument();

    const saveBtn = screen.getByRole('button', { name: /save strategy/i });
    expect(saveBtn).toBeEnabled();
    await user.click(saveBtn);
    expect(onSave).toHaveBeenCalledWith({
      kind: 'dividend_reinvestment',
      name: 'Dividend Reinvestment (Water-Fill)',
      policy: 'water_fill',
    });

    // After saving Water-Fill, switching to DRIP should still allow saving DRIP
    rerender(
      <StrategyEditor
        strategies={[
          {
            kind: 'dividend_reinvestment',
            name: 'Dividend Reinvestment (Water-Fill)',
            policy: 'water_fill',
          },
        ]}
        onSaveStrategy={onSave}
      />
    );
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'dividend_reinvestment');
    expect(screen.getByRole('button', { name: /already saved/i })).toBeDisabled();

    await user.click(screen.getByRole('button', { name: /same equity \(drip\)/i }));
    expect(screen.getByText('Dividend Reinvestment (DRIP)')).toBeInTheDocument();
    const saveDripBtn = screen.getByRole('button', { name: /save strategy/i });
    expect(saveDripBtn).toBeEnabled();
    await user.click(saveDripBtn);
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'dividend_reinvestment',
      name: 'Dividend Reinvestment (DRIP)',
      policy: 'drip',
    });
  });

  it('creates Fixed Ratio, Fixed Debt, and Max Leverage strategies with default ^IRX + 1.5% and custom fixed borrow rates', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();

    render(<StrategyEditor strategies={[]} onSaveStrategy={onSave} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'leverage');

    // Default mode is Fixed Ratio with ^IRX + 1.5% spread pre-filled
    expect(screen.getByLabelText(/spread above \^irx/i)).toHaveValue(1.5);
    await user.type(screen.getByLabelText(/target leverage/i), '1.5');
    expect(screen.getByText('Fixed Leverage 1.5x Monthly (^IRX + 1.5%)')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'leverage',
      name: 'Fixed Leverage 1.5x Monthly (^IRX + 1.5%)',
      mode: {
        mode: 'fixed_ratio',
        target_leverage: 1.5,
        check_frequency: 'monthly',
      },
      borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
    });

    // Switch to Leverage -> Fixed Debt with custom Fixed 6.5% borrow rate
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'leverage');
    await user.click(screen.getByRole('button', { name: /^fixed debt$/i }));
    await user.type(screen.getByLabelText(/debt amount/i), '5000');
    await user.selectOptions(screen.getByLabelText(/check cadence/i), 'quarterly');
    await user.click(screen.getByRole('button', { name: /^fixed %$/i }));
    await user.type(screen.getByLabelText(/annual borrow rate/i), '6.5');
    expect(screen.getByText('Fixed Debt $5,000 Quarterly (6.5% fixed)')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'leverage',
      name: 'Fixed Debt $5,000 Quarterly (6.5% fixed)',
      mode: {
        mode: 'fixed_debt',
        debt_amount: 5000,
        check_frequency: 'quarterly',
      },
      borrow_rate: { kind: 'fixed', rate_pct: 6.5 },
    });

    // Switch to Leverage -> Max Leverage
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'leverage');
    await user.click(screen.getByRole('button', { name: /^max leverage$/i }));
    await user.type(screen.getByLabelText(/max leverage \(x\)/i), '2');
    expect(screen.getByText('Max Leverage 2x (^IRX + 1.5%)')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'leverage',
      name: 'Max Leverage 2x (^IRX + 1.5%)',
      mode: {
        mode: 'max_leverage',
        max_leverage: 2,
      },
      borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
    });
  });

  it('creates Volatility Targeting with explicit Breadth-Scaled and Fixed target modes without a Max Leverage input', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();

    render(<StrategyEditor strategies={[]} onSaveStrategy={onSave} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'volatility_targeting');
    expect(screen.queryByLabelText(/max leverage/i)).not.toBeInTheDocument();

    await user.type(screen.getByLabelText(/^target volatility \(%\)$/i), '15');
    await user.type(screen.getByLabelText(/vol lookback/i), '63');
    expect(screen.getByText('Vol Target 15% 63d Weekly Breadth')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'volatility_targeting',
      name: 'Vol Target 15% 63d Weekly Breadth',
      target_vol_pct: 15,
      vol_lookback_days: 63,
      target_mode: 'breadth_scaled',
      check_frequency: 'weekly',
    });

    // Switch to Fixed mode
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'volatility_targeting');
    await user.click(screen.getByRole('button', { name: /^fixed$/i }));
    await user.type(screen.getByLabelText(/^target volatility \(%\)$/i), '12');
    await user.type(screen.getByLabelText(/vol lookback/i), '20');
    expect(screen.getByText('Vol Target 12% 20d Weekly')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'volatility_targeting',
      name: 'Vol Target 12% 20d Weekly',
      target_vol_pct: 12,
      vol_lookback_days: 20,
      target_mode: 'fixed',
      check_frequency: 'weekly',
    });
  });

  it('creates Annual Tax Drag strategies with default 32/15/15% FIFO and custom HIFO rates', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();

    render(<StrategyEditor strategies={[]} onSaveStrategy={onSave} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'tax_drag');
    expect(screen.getByText('Tax Drag (FIFO 32/15/15%)')).toBeInTheDocument();

    // Pre-filled defaults save cleanly on click
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'tax_drag',
      name: 'Tax Drag (FIFO 32/15/15%)',
      lot_method: 'fifo',
      short_term_rate_pct: 32,
      long_term_rate_pct: 15,
      dividend_rate_pct: 15,
    });

    // Customize to HIFO 37/20/20%
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'tax_drag');
    await user.click(screen.getByRole('button', { name: /^hifo$/i }));
    const stInput = screen.getByLabelText(/short-term tax rate \(%\)/i);
    const ltInput = screen.getByLabelText(/long-term tax rate \(%\)/i);
    const divInput = screen.getByLabelText(/dividend tax rate \(%\)/i);
    await user.clear(stInput);
    await user.type(stInput, '37');
    await user.clear(ltInput);
    await user.type(ltInput, '20');
    await user.clear(divInput);
    await user.type(divInput, '20');

    expect(screen.getByText('Tax Drag (HIFO 37/20/20%)')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /save strategy/i }));
    expect(onSave).toHaveBeenLastCalledWith({
      kind: 'tax_drag',
      name: 'Tax Drag (HIFO 37/20/20%)',
      lot_method: 'hifo',
      short_term_rate_pct: 37,
      long_term_rate_pct: 20,
      dividend_rate_pct: 20,
    });
  });

  it('enforces the 5-to-504 trading day vol lookback bound on Risk Parity in input attributes and validation messaging', async () => {
    const user = userEvent.setup();
    render(<StrategyEditor strategies={[]} onSaveStrategy={vi.fn()} />);

    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'risk_parity');
    const lookbackInput = screen.getByLabelText(/vol lookback/i);
    expect(lookbackInput).toHaveAttribute('min', '5');
    expect(lookbackInput).toHaveAttribute('max', '504');

    await user.type(lookbackInput, '600');
    expect(screen.getByRole('button', { name: /save strategy/i })).toBeDisabled();
    expect(
      screen.getByText(/volatility lookback must be between 5 and 504 trading days/i)
    ).toBeInTheDocument();
  });
});
