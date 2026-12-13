import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import {
  applyPriceFeedOverride,
  removeOrDisablePriceFeed,
  resetPriceFeedToDefault,
  validatePriceFeedOverride,
} from '../lib/domain/priceFeed';
import type { Portfolio, PriceFeedRule } from '../types';
import { PriceFeedsPage } from './PriceFeedsPage';

vi.mock('../lib/tickerSearchApi', () => ({
  searchTickers: vi.fn().mockResolvedValue([]),
}));

const SAMPLE_PORTFOLIOS: Portfolio[] = [
  {
    name: 'Stacked Gold',
    slices: [
      { kind: 'ticker', symbol: 'SPY', weight: 50 },
      { kind: 'ticker', symbol: 'GLD', weight: 50 },
    ],
  },
];

function Harness({ initialOverrides = {} }: { initialOverrides?: Record<string, PriceFeedRule> }) {
  const [overrides, setOverrides] = useState<Record<string, PriceFeedRule>>(initialOverrides);
  return (
    <PriceFeedsPage
      priceFeedOverrides={overrides}
      portfolios={SAMPLE_PORTFOLIOS}
      onSavePriceFeed={(target, rule, editingTarget) => {
        const base =
          editingTarget && editingTarget !== target
            ? removeOrDisablePriceFeed(overrides, editingTarget)
            : overrides;
        const validated = validatePriceFeedOverride(base, target, rule);
        if (!validated.ok) return { ok: false, error: validated.error };
        setOverrides(
          applyPriceFeedOverride(base, validated.normalizedTarget, validated.normalizedRule)
        );
        return { ok: true };
      }}
      onDisableOrDeletePriceFeed={(target) =>
        setOverrides((prev) => removeOrDisablePriceFeed(prev, target))
      }
      onResetPriceFeed={(target) => setOverrides((prev) => resetPriceFeedToDefault(prev, target))}
      onResetAllPriceFeeds={() => setOverrides({})}
    />
  );
}

describe('PriceFeedsPage', () => {
  it('renders built-in catalog feeds, allows editing GLDM into a pre-inception stitch, and supports disabling/resetting', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    expect(screen.getByText('GLDM')).toBeInTheDocument();
    expect(screen.getByText('IBIT')).toBeInTheDocument();
    expect(screen.getByText('AVUV')).toBeInTheDocument();
    expect(screen.getByText('GDE')).toBeInTheDocument();

    // Edit built-in GLDM (Full Proxy -> GLD) into a Pre-Inception Stitch with 10 bps drag
    await user.click(screen.getByRole('button', { name: 'Edit price feed GLDM' }));
    expect(screen.getByLabelText(/target ticker/i)).toHaveValue('GLDM');
    expect(screen.getByLabelText(/proxy source feed/i)).toHaveValue('GLD');

    const modeGroup = screen.getByRole('group', { name: /extension mode/i });
    await user.click(within(modeGroup).getByRole('button', { name: /pre-inception stitch/i }));

    const stitchTicker = screen.getByLabelText(/backfill ticker or defillama id/i);
    await user.type(stitchTicker, 'GLD');
    const feeInput = screen.getByLabelText(/annual fee drag/i);
    await user.clear(feeInput);
    await user.type(feeInput, '10');
    await user.click(screen.getByRole('button', { name: /update price feed/i }));

    expect(screen.getByText(/stitch gld before live inception · 10 bps\/yr drag/i)).toBeInTheDocument();
    expect(screen.getByText('Modified')).toBeInTheDocument();

    // Reset GLDM back to default
    await user.click(screen.getByRole('button', { name: 'Reset GLDM to default' }));
    expect(screen.getByText(/full history → gld/i)).toBeInTheDocument();

    // Disable IBIT default -> shows Disabled badge and raw live feed message
    await user.click(screen.getByRole('button', { name: 'Disable default price feed IBIT' }));
    expect(screen.getByText(/raw live feed only/i)).toBeInTheDocument();
    expect(screen.getByText('Disabled')).toBeInTheDocument();
  });

  it('adds a custom DefiLlama full proxy and deletes it cleanly', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    await user.type(screen.getByLabelText(/target ticker/i), 'HYPE');
    const modeGroup = screen.getByRole('group', { name: /extension mode/i });
    await user.click(within(modeGroup).getByRole('button', { name: /full history proxy/i }));
    await user.type(screen.getByLabelText(/proxy source feed/i), 'dl:coingecko:hyperliquid');
    await user.click(screen.getByRole('button', { name: /save price feed/i }));

    expect(screen.getByText('HYPE')).toBeInTheDocument();
    expect(screen.getByText('DefiLlama')).toBeInTheDocument();
    expect(screen.getByText(/full history → dl:coingecko:hyperliquid/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Delete price feed HYPE' }));
    expect(screen.queryByText(/full history → dl:coingecko:hyperliquid/i)).not.toBeInTheDocument();
  });

  it('displays DBMF as a staggered synthetic portfolio with fee addback and supports editing its inception mode and negative bps', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    expect(screen.getByText('DBMF')).toBeInTheDocument();
    expect(
      screen.getByText(/CTA Mutual Fund Basket \(1\.35x\) · staggered inception/i)
    ).toBeInTheDocument();
    expect(screen.getByText(/\+75 bps\/yr fee addback/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Edit price feed DBMF' }));

    const inceptionGroup = screen.getByRole('group', { name: /holding inception mode/i });
    const staggeredBtn = within(inceptionGroup).getByRole('button', {
      name: /available slices \(staggered\)/i,
    });
    const commonBtn = within(inceptionGroup).getByRole('button', { name: /common start/i });
    expect(staggeredBtn).toHaveAttribute('aria-pressed', 'true');

    const feeInput = screen.getByLabelText(/annual fee drag/i);
    expect(feeInput).toHaveValue(-75);

    await user.click(commonBtn);
    await user.clear(feeInput);
    await user.type(feeInput, '-50');
    await user.click(screen.getByRole('button', { name: /update price feed/i }));

    expect(screen.getByText(/\+50 bps\/yr fee addback/i)).toBeInTheDocument();
    expect(
      screen.queryByText(/CTA Mutual Fund Basket \(1\.35x\) · staggered inception/i)
    ).not.toBeInTheDocument();
    expect(screen.getByText('Modified')).toBeInTheDocument();
  });

  it('uses Backfill Cutoff with At Ticker Launch (Auto) and Custom Date toggle labels for pre-inception stitches', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    await user.click(screen.getByRole('button', { name: 'Edit price feed GDE' }));

    expect(screen.getByText('Backfill Cutoff')).toBeInTheDocument();
    const autoBtn = screen.getByRole('button', { name: /at ticker launch \(auto\)/i });
    const customBtn = screen.getByRole('button', { name: /custom date/i });
    expect(autoBtn).toHaveAttribute('aria-pressed', 'true');
    expect(customBtn).toHaveAttribute('aria-pressed', 'false');
    expect(
      screen.getByText(/uses backfill strictly before this date, then switches to live ticker prices/i)
    ).toBeInTheDocument();

    await user.click(customBtn);
    expect(customBtn).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByLabelText(/splice cutoff date/i)).toBeInTheDocument();
  });
});
