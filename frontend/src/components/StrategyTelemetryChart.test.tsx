import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { StrategyTelemetryPoint } from '../types';
import { ExposureAllocationSection } from './StrategyTelemetryChart';

const SAMPLE_TELEMETRY: StrategyTelemetryPoint[] = [
  {
    date: '2024-01-02',
    gross_exposure_pct: 145,
    trend_exposure: 1.0,
    ticker_trend_exposure: { VT: 1.0, GLDM: 1.0 },
    weights: { VT: 60, GLDM: 40 },
  },
  {
    date: '2024-01-03',
    gross_exposure_pct: 95,
    trend_exposure: 0.5,
    ticker_trend_exposure: { VT: 1.0, GLDM: 0.0 },
    weights: { VT: 55, GLDM: 40, CASH: 5 },
  },
];

describe('ExposureAllocationSection', () => {
  it('displays collapsed by default with summary pills and expands to show leverage and weights charts', async () => {
    const user = userEvent.setup();
    render(
      <ExposureAllocationSection
        portfolioLabel="Basic Trend Following"
        telemetry={SAMPLE_TELEMETRY}
        chartDates={['2024-01-02', '2024-01-03']}
      />
    );

    const toggle = screen.getByRole('button', { name: /exposure & allocation/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(toggle).toHaveTextContent('Basic Trend Following');
    expect(toggle).toHaveTextContent(/peak: 145%/i);
    expect(screen.queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/portfolio weights over time/i)).not.toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(/gross exposure & leverage/i)).toBeInTheDocument();
    expect(screen.getByText(/portfolio weights over time/i)).toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();
  });

  it('supports controlled expanded state and highlights the active Vol Target or Risk Parity chart', async () => {
    const user = userEvent.setup();
    const onExpandedChange = vi.fn();
    render(
      <ExposureAllocationSection
        portfolioLabel="Basic Trend Following"
        telemetry={SAMPLE_TELEMETRY}
        chartDates={['2024-01-02', '2024-01-03']}
        expanded
        onExpandedChange={onExpandedChange}
        highlightedStrategy="vol_targeting"
      />
    );

    const toggle = screen.getByRole('button', { name: /exposure & allocation/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(/gross exposure & leverage/i)).toBeInTheDocument();
    expect(screen.getByText(/vol target filter/i)).toBeInTheDocument();

    await user.click(toggle);
    expect(onExpandedChange).toHaveBeenCalledWith(false);
  });

  it('shows a disabled toggle with an explanation when neither Vol Targeting nor Risk Parity applies, and renders only the enabled chart when one applies', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <ExposureAllocationSection
        portfolioLabel="Trend Only"
        telemetry={SAMPLE_TELEMETRY}
        chartDates={['2024-01-02', '2024-01-03']}
        showLeverage={false}
        showWeights={false}
        expanded
      />
    );
    const disabledToggle = screen.getByRole('button', { name: /exposure & allocation/i });
    expect(disabledToggle).toBeDisabled();
    expect(disabledToggle).toHaveAttribute('aria-expanded', 'false');
    expect(disabledToggle).toHaveAttribute(
      'title',
      expect.stringMatching(/volatility targeting, leverage, or risk parity/i)
    );
    expect(
      screen.getByText(/requires volatility targeting, leverage, or risk parity/i)
    ).toBeInTheDocument();
    expect(screen.queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();
    await user.click(disabledToggle);
    expect(screen.queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();

    rerender(
      <ExposureAllocationSection
        portfolioLabel="Vol Only"
        telemetry={SAMPLE_TELEMETRY}
        chartDates={['2024-01-02', '2024-01-03']}
        showLeverage
        showWeights={false}
        expanded
      />
    );
    const enabledToggle = screen.getByRole('button', { name: /exposure & allocation/i });
    expect(enabledToggle).toBeEnabled();
    expect(screen.getByText(/gross exposure & leverage/i)).toBeInTheDocument();
    expect(screen.queryByText(/portfolio weights over time/i)).not.toBeInTheDocument();
  });
});
