import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type { Portfolio } from '../lib/portfolioStore';
import { portfolioKey, type Strategy } from '../lib/strategyStore';
import { PortfolioBuilder, type TestRunConfig } from './PortfolioBuilder';

const DEFAULT_PORTFOLIOS: Portfolio[] = [
  {
    name: 'Bogle 3-Fund',
    slices: [
      { kind: 'ticker', symbol: 'VTI', weight: 60 },
      { kind: 'ticker', symbol: 'VXUS', weight: 20 },
      { kind: 'ticker', symbol: 'BND', weight: 20 },
    ],
  },
  {
    name: 'Kai Wealth',
    slices: [
      { kind: 'ticker', symbol: 'JAAA', weight: 40 },
      { kind: 'ticker', symbol: 'GLDM', weight: 60 },
    ],
  },
];

function makeConfig(overrides: Partial<TestRunConfig> = {}): TestRunConfig {
  return {
    selectedPortfolioKey: portfolioKey(DEFAULT_PORTFOLIOS[0]),
    strategies: [],
    benchmarkTicker: 'VT',
    alignToBenchmarks: true,
    initialCapital: '10000',
    riskFreeRate: { kind: 'historical' },
    ...overrides,
  };
}

function Harness({
  initial = makeConfig(),
  onRun = vi.fn(),
  portfolios = DEFAULT_PORTFOLIOS,
  strategies = [],
  onDeletePortfolio,
  onDeleteStrategy,
  onManagePortfolios,
  onManageStrategies,
}: {
  initial?: TestRunConfig;
  onRun?: () => void;
  portfolios?: Portfolio[];
  strategies?: Strategy[];
  onDeletePortfolio?: (portfolio: Portfolio) => void;
  onDeleteStrategy?: (id: string) => void;
  onManagePortfolios?: () => void;
  onManageStrategies?: () => void;
}) {
  const [config, setConfig] = useState<TestRunConfig>(initial);
  return (
    <PortfolioBuilder
      config={config}
      onChange={setConfig}
      onRun={onRun}
      loading={false}
      portfolios={portfolios}
      strategies={strategies}
      onDeletePortfolio={onDeletePortfolio}
      onDeleteStrategy={onDeleteStrategy}
      onManagePortfolios={onManagePortfolios}
      onManageStrategies={onManageStrategies}
    />
  );
}

describe('PortfolioBuilder (Home Test Panel)', () => {
  it('starts collapsed by default and expands/collapses when toggled', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    const toggle = screen.getByRole('button', { name: /create backtest/i });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: /^test$/i })).not.toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('button', { name: /^test$/i })).toBeInTheDocument();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
  });

  it('picks a saved portfolio, attaches optional strategies, previews base name or base + short strategy tags, and runs Test', async () => {
    const user = userEvent.setup();
    const onRun = vi.fn();
    const strategies: Strategy[] = [
      {
        kind: 'dca',
        name: 'Weekly +$100 DCA',
        direction: 'contribute',
        amount: 100,
        frequency: 'weekly',
      },
      {
        kind: 'drift_band_rebalance',
        name: 'Drift Band ±3%',
        threshold_pct: 3,
      },
    ];

    render(<Harness onRun={onRun} strategies={strategies} />);

    await user.click(screen.getByRole('button', { name: /create backtest/i }));

    // Pick Kai Wealth with no strategies -> preview is just its base name
    const portfoliosGroup = screen.getByRole('group', { name: /saved portfolios/i });
    await user.click(within(portfoliosGroup).getByRole('button', { name: /^kai wealth/i }));
    expect(screen.getByText(/test label:/i)).toHaveTextContent('Test label: Kai Wealth');

    // Attach strategies -> preview becomes "Kai Wealth $100/week ±3% rebalance"
    await user.click(screen.getByRole('button', { name: 'Drift Band ±3%' }));
    await user.click(screen.getByRole('button', { name: 'Weekly +$100 DCA' }));
    expect(screen.getByText(/2 added/i)).toBeInTheDocument();
    expect(screen.getByText(/test label:/i)).toHaveTextContent(
      'Test label: Kai Wealth $100/week ±3% rebalance'
    );

    await user.click(screen.getByRole('button', { name: /^test$/i }));
    expect(onRun).toHaveBeenCalledTimes(1);
  });

  it('invokes onDeleteStrategy when clicking X on a strategy pill without toggling attachment', async () => {
    const user = userEvent.setup();
    const onDeleteStrategy = vi.fn();
    const strategies: Strategy[] = [
      {
        kind: 'dca',
        name: 'Weekly +$100',
        direction: 'contribute',
        amount: 100,
        frequency: 'weekly',
      },
    ];

    render(<Harness strategies={strategies} onDeleteStrategy={onDeleteStrategy} />);

    await user.click(screen.getByRole('button', { name: /create backtest/i }));
    await user.click(screen.getByRole('button', { name: /remove saved strategy weekly \+\$100/i }));

    expect(onDeleteStrategy).toHaveBeenCalledWith('dca:contribute:100:weekly');
    expect(screen.getByRole('button', { name: 'Weekly +$100' })).toHaveAttribute(
      'aria-pressed',
      'false'
    );
  });

  it('disables the strategy pill delete X when another saved portfolio uses that strategy', async () => {
    const user = userEvent.setup();
    const onDeleteStrategy = vi.fn();
    const drift: Strategy = {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const portfolios: Portfolio[] = [
      {
        name: 'Plain Equity',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
      {
        name: 'Slow & Steady',
        slices: [{ kind: 'ticker', symbol: 'BND', weight: 100 }],
        strategies: [drift],
      },
    ];

    render(
      <Harness
        portfolios={portfolios}
        strategies={[drift]}
        onDeleteStrategy={onDeleteStrategy}
      />
    );

    await user.click(screen.getByRole('button', { name: /create backtest/i }));
    const removeBtn = screen.getByRole('button', { name: /remove saved strategy drift band ±3%/i });
    expect(removeBtn).toBeDisabled();
    expect(removeBtn).toHaveAttribute('title', expect.stringContaining('Slow & Steady'));
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /cannot delete — used by slow & steady/i.test(el.textContent ?? ''))
    ).toBe(true);
  });

  it('explains why the Test button is disabled when no saved portfolios exist', async () => {
    const user = userEvent.setup();
    render(<Harness portfolios={[]} />);

    await user.click(screen.getByRole('button', { name: /create backtest/i }));
    expect(screen.getByRole('button', { name: /^test$/i })).toBeDisabled();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /create a portfolio first/i.test(el.textContent ?? ''))
    ).toBe(true);
  });

  it('provides Manage links, shows Sync Start Dates and capital/risk-free inputs directly in the main form, and omits portfolio-level date inputs', async () => {
    const user = userEvent.setup();
    const onManagePortfolios = vi.fn();
    const onManageStrategies = vi.fn();
    render(
      <Harness
        onManagePortfolios={onManagePortfolios}
        onManageStrategies={onManageStrategies}
      />
    );

    await user.click(screen.getByRole('button', { name: /create backtest/i }));
    await user.click(screen.getByRole('button', { name: /manage portfolios/i }));
    expect(onManagePortfolios).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: /manage strategies/i }));
    expect(onManageStrategies).toHaveBeenCalledTimes(1);

    expect(screen.getByText('Sync Start Dates')).toBeInTheDocument();
    const syncedBtn = screen.getByRole('button', { name: 'Synced' });
    const fullHistoryBtn = screen.getByRole('button', { name: 'Full History' });
    expect(syncedBtn).toHaveAttribute('aria-pressed', 'true');
    expect(fullHistoryBtn).toHaveAttribute('aria-pressed', 'false');

    await user.click(fullHistoryBtn);
    expect(syncedBtn).toHaveAttribute('aria-pressed', 'false');
    expect(fullHistoryBtn).toHaveAttribute('aria-pressed', 'true');

    await user.click(syncedBtn);
    expect(syncedBtn).toHaveAttribute('aria-pressed', 'true');
    expect(fullHistoryBtn).toHaveAttribute('aria-pressed', 'false');

    expect(screen.queryByRole('button', { name: /advanced settings/i })).not.toBeInTheDocument();

    const capitalInput = screen.getByLabelText(/initial capital/i);
    expect(capitalInput).toHaveValue('$10,000');

    await user.clear(capitalInput);
    await user.type(capitalInput, '250000');
    expect(capitalInput).toHaveValue('$250,000');

    expect(screen.getByLabelText(/risk-free rate/i)).toBeInTheDocument();
    expect(screen.queryByLabelText(/^start date$/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/^end date$/i)).not.toBeInTheDocument();
  });

  it('differentiates built-in portfolio strategies from user-added overlay strategies and excludes built-ins from the preview label', async () => {
    const user = userEvent.setup();
    const rpStrategy: Strategy = {
      kind: 'risk_parity',
      name: 'Risk Parity 63d',
      vol_lookback_days: 63,
      check_frequency: 'weekly',
    };
    const strategies: Strategy[] = [
      rpStrategy,
      {
        kind: 'dca',
        name: 'Weekly +$100 DCA',
        direction: 'contribute',
        amount: 100,
        frequency: 'weekly',
      },
    ];
    const prometheus: Portfolio = {
      name: 'Prometheus Full Trend',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      strategies: [rpStrategy],
    };

    render(<Harness portfolios={[prometheus]} strategies={strategies} />);
    await user.click(screen.getByRole('button', { name: /create backtest/i }));

    const builtInList = screen.getByRole('list', { name: /built-in portfolio strategies/i });
    expect(within(builtInList).getByText('Risk Parity 63d')).toBeInTheDocument();
    expect(screen.getByText(/test label:/i)).toHaveTextContent(
      'Test label: Prometheus Full Trend'
    );

    await user.click(screen.getByRole('button', { name: 'Weekly +$100 DCA' }));
    expect(screen.getByText(/test label:/i)).toHaveTextContent(
      'Test label: Prometheus Full Trend $100/week'
    );
  });

  it('requires a valid Benchmark Ticker (defaults to VT, uppercases input, and disables Test when empty or invalid)', async () => {
    const user = userEvent.setup();
    render(<Harness />);

    await user.click(screen.getByRole('button', { name: /create backtest/i }));
    const benchInput = screen.getByLabelText(/^benchmark ticker/i);
    expect(benchInput).toHaveValue('VT');
    expect(benchInput).toBeRequired();
    expect(
      screen.queryByRole('button', { name: /clear benchmark ticker/i })
    ).not.toBeInTheDocument();

    await user.clear(benchInput);
    expect(benchInput).toHaveValue('');
    expect(screen.getByRole('button', { name: /^test$/i })).toBeDisabled();
    expect(
      screen
        .getAllByRole('tooltip')
        .some((el) => /enter a benchmark ticker/i.test(el.textContent ?? ''))
    ).toBe(true);

    await user.type(benchInput, '!!!');
    expect(screen.getByRole('button', { name: /^test$/i })).toBeDisabled();

    await user.clear(benchInput);
    await user.type(benchInput, 'qqq');
    expect(benchInput).toHaveValue('QQQ');
    expect(screen.getByRole('button', { name: /^test$/i })).toBeEnabled();
  });
});
