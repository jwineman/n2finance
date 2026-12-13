import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { copyChartScreenshot } from '../lib/chartScreenshot';
import type { CommonBacktestView, PerformanceMetrics, StrategyTelemetryPoint } from '../types';
import { EquityChart } from './EquityChart';

vi.mock('../lib/chartScreenshot', () => ({
  copyChartScreenshot: vi.fn(),
}));

function makeMetrics(): PerformanceMetrics {
  return {
    cagr: 0.1,
    annualized_volatility: 0.12,
    max_drawdown: -0.15,
    max_drawdown_peak_date: '2024-01-01',
    max_drawdown_trough_date: '2024-06-01',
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
    risk_free_rate_pct: 0,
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
      {
        kind: 'benchmark',
        ticker: 'SPY',
        label: 'S&P 500',
        description: 'SPY',
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        same_window: true,
        expense_ratio_pct: 0.09,
        metrics: makeMetrics(),
      },
    ],
    series: [
      {
        date: '2024-01-02',
        benchmarks: { VT: 10000, SPY: 10000 },
        benchmark_dds: { VT: 0, SPY: 0 },
        rebalanced: false,
      },
    ],
  };
}

describe('EquityChart screenshot camera button', () => {
  const mockedCopyScreenshot = vi.mocked(copyChartScreenshot);

  beforeEach(() => {
    mockedCopyScreenshot.mockReset();
    mockedCopyScreenshot.mockResolvedValue('copied');
  });

  it('copies a screenshot of the chart with visible series legend when clicking the camera icon', async () => {
    const user = userEvent.setup();
    render(
      <EquityChart
        data={makeView()}
        hidden={{ portfolio: true, SPY: true }}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
      />
    );

    const cameraBtn = screen.getByRole('button', { name: /copy chart screenshot/i });
    await user.click(cameraBtn);

    await waitFor(() => {
      expect(mockedCopyScreenshot).toHaveBeenCalledTimes(1);
    });

    const [containerEl, options] = mockedCopyScreenshot.mock.calls[0];
    expect(containerEl).toBeInstanceOf(HTMLElement);
    expect(options.title).toContain('Growth of $10,000');
    expect(options.subtitle).toContain('2024-01-02');
    expect(options.legend).toEqual([{ label: 'Global Stock Market', color: '#60a5fa' }]);
    expect(cameraBtn).toHaveTextContent(/copied/i);

    const notification = screen.getByRole('status');
    expect(notification).toHaveTextContent(/chart screenshot copied to clipboard/i);
  });

  it('shows a clear notification when clipboard is unavailable and falls back to PNG download', async () => {
    mockedCopyScreenshot.mockResolvedValue('downloaded');
    const user = userEvent.setup();
    render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
      />
    );

    const cameraBtn = screen.getByRole('button', { name: /copy chart screenshot/i });
    await user.click(cameraBtn);

    await waitFor(() => {
      expect(cameraBtn).toHaveTextContent(/saved png/i);
    });
    expect(screen.getByRole('status')).toHaveTextContent(/downloaded.*png|saved as png/i);
  });

  it('shows an error alert notification and Failed button label when screenshot capture fails', async () => {
    mockedCopyScreenshot.mockRejectedValue(new Error('Failed to rasterize chart SVG'));
    const user = userEvent.setup();
    render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
      />
    );

    const cameraBtn = screen.getByRole('button', { name: /copy chart screenshot/i });
    await user.click(cameraBtn);

    await waitFor(() => {
      expect(cameraBtn).toHaveTextContent(/failed/i);
    });
    expect(screen.getByRole('alert')).toHaveTextContent(/could not copy chart screenshot/i);
  });

  it('toggles between Money-Weighted and Time-Weighted mode with info explanations when DCA is active', async () => {
    const user = userEvent.setup();
    const onChangeDcaMode = vi.fn();
    render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
        dcaSummary={{
          total_contributed: 6000,
          total_withdrawn: 0,
          net_invested: 16000,
          ending_value: 19500,
          dollar_gain: 3500,
          benchmark_ending_values: { SPY: 19000 },
        }}
        dcaMode="dollar"
        onChangeDcaMode={onChangeDcaMode}
      />
    );

    expect(screen.getByRole('heading', { name: /money-weighted/i })).toBeInTheDocument();
    const mwBtn = screen.getByRole('button', { name: /money-weighted/i });
    const twBtn = screen.getByRole('button', { name: /time-weighted/i });
    expect(mwBtn).toHaveAccessibleDescription(/actual portfolio dollar value/i);
    expect(twBtn).toHaveAccessibleDescription(/strips out external deposits/i);
    expect(screen.queryByLabelText(/about money-weighted/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/about time-weighted/i)).not.toBeInTheDocument();
    expect(screen.getByText(/\+\$6,000/)).toBeInTheDocument();

    await user.click(twBtn);
    expect(onChangeDcaMode).toHaveBeenCalledWith('twr');
  });

  it('renders graph date range presets and inputs and notifies parent without mutating data', async () => {
    const user = userEvent.setup();
    const onChangeDateRange = vi.fn();
    render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
        dateRange={{ startDate: '', endDate: '' }}
        availableDateBounds={{ minDate: '2015-01-02', maxDate: '2024-01-04' }}
        onChangeDateRange={onChangeDateRange}
      />
    );

    const rangeGroup = screen.getByRole('group', { name: /chart date range/i });
    expect(rangeGroup).toBeInTheDocument();
    expect(rangeGroup).toHaveTextContent(/1 trading day \(1\.00 yrs\)/i);
    expect(screen.getByRole('button', { name: 'MAX' })).toHaveAttribute('aria-pressed', 'true');

    // Defaults From/To date pickers to the maximum allowed start and end dates instead of empty
    const startPicker = screen.getByRole('button', { name: /chart start date/i });
    const endPicker = screen.getByRole('button', { name: /chart end date/i });
    expect(startPicker).toHaveTextContent('2024-01-02');
    expect(endPicker).toHaveTextContent('2024-01-04');

    await user.click(screen.getByRole('button', { name: '1Y' }));
    expect(onChangeDateRange).toHaveBeenLastCalledWith({
      startDate: '2023-01-04',
      endDate: '',
    });

    await user.click(screen.getByRole('button', { name: 'YTD' }));
    expect(onChangeDateRange).toHaveBeenLastCalledWith({
      startDate: '2024-01-01',
      endDate: '',
    });

    await user.click(startPicker);
    const calendar = screen.getByRole('dialog', { name: /chart start date calendar/i });
    await user.selectOptions(within(calendar).getByLabelText('Year'), '2020');
    await user.selectOptions(within(calendar).getByLabelText('Month'), '2');
    await user.click(within(calendar).getByRole('button', { name: '2020-03-01' }));
    expect(onChangeDateRange).toHaveBeenLastCalledWith({
      startDate: '2020-03-01',
      endDate: '',
    });
  });

  it('always shows a Reset range button that is disabled on the full range and clears a custom range', async () => {
    const user = userEvent.setup();
    const onChangeDateRange = vi.fn();
    const renderWithRange = (dateRange: { startDate: string; endDate: string }) =>
      render(
        <EquityChart
          data={makeView()}
          hidden={{}}
          onToggleSeries={vi.fn()}
          scale="linear"
          onChangeScale={vi.fn()}
          showRebalances
          onToggleRebalances={vi.fn()}
          dateRange={dateRange}
          availableDateBounds={{ minDate: '2015-01-02', maxDate: '2024-01-04' }}
          onChangeDateRange={onChangeDateRange}
        />
      );

    const full = renderWithRange({ startDate: '', endDate: '' });
    expect(screen.getByRole('button', { name: /reset range/i })).toBeDisabled();
    full.unmount();

    renderWithRange({ startDate: '2020-03-01', endDate: '' });
    const reset = screen.getByRole('button', { name: /reset range/i });
    expect(reset).toBeEnabled();
    await user.click(reset);
    expect(onChangeDateRange).toHaveBeenLastCalledWith({ startDate: '', endDate: '' });
  });

  it('shows multi-select pinned events and green/yellow/red Trend background shading summary', async () => {
    const user = userEvent.setup();
    const onRemoveSelectedEvent = vi.fn();
    const onClearSelectedEvents = vi.fn();
    const onClearStrategyFilter = vi.fn();
    const onClearTradeFilter = vi.fn();
    const onChangeTickerFilter = vi.fn();
    const ev1 = {
      date: '2024-01-03',
      portfolio_value: 10500,
      triggers: [{ kind: 'signal' as const, strategy: 'Trend 21/126d Weekly' }],
      weights_before: { VT: 60, SPY: 40 },
      weights_after: { VT: 20, SPY: 30, CASH: 50 },
      trades: [{ ticker: 'VT', side: 'sell' as const, shares: 60, dollar_amount: 6000, price: 100 }],
    };
    const ev2 = {
      date: '2024-01-04',
      portfolio_value: 10400,
      triggers: [{ kind: 'signal' as const, strategy: 'Trend 21/126d Weekly' }],
      weights_before: { VT: 20, SPY: 30, CASH: 50 },
      weights_after: { CASH: 100 },
      trades: [{ ticker: 'VT', side: 'sell' as const, shares: 20, dollar_amount: 2000, price: 100 }],
    };
    const telemetry: StrategyTelemetryPoint[] = [
      {
        date: '2024-01-02',
        gross_exposure_pct: 140,
        trend_exposure: 1.0,
        ticker_trend_exposure: { VT: 1.0, IBIT: 1.0 },
        weights: { VT: 60, SPY: 40 },
      },
      {
        date: '2024-01-03',
        gross_exposure_pct: 50,
        trend_exposure: 0.5,
        ticker_trend_exposure: { VT: 0.5, IBIT: 0.0 },
        weights: { VT: 20, SPY: 30, CASH: 50 },
      },
      {
        date: '2024-01-04',
        gross_exposure_pct: 0,
        trend_exposure: 0.0,
        ticker_trend_exposure: { VT: 0.0, IBIT: 0.0 },
        weights: { CASH: 100 },
      },
    ];
    const viewWithSeries = {
      ...makeView(),
      series: [
        { date: '2024-01-02', benchmarks: { VT: 10000, SPY: 10000 }, benchmark_dds: { VT: 0, SPY: 0 }, rebalanced: false },
        { date: '2024-01-03', benchmarks: { VT: 10500, SPY: 10200 }, benchmark_dds: { VT: 0, SPY: 0 }, rebalanced: false },
        { date: '2024-01-04', benchmarks: { VT: 10400, SPY: 10300 }, benchmark_dds: { VT: -0.01, SPY: 0 }, rebalanced: false },
      ],
    };

    render(
      <EquityChart
        data={viewWithSeries}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances={false}
        onToggleRebalances={vi.fn()}
        activePortfolioKey="VT"
        rebalanceMarkers={{
          events: [ev1, ev2],
          strategyLabel: 'Trend 21/126d Weekly',
          strategyVisualKind: 'trend_following',
          tradeSide: 'all',
          ticker: 'VT',
          selectedEvents: [ev1, ev2],
          telemetry,
        }}
        onRemoveSelectedEvent={onRemoveSelectedEvent}
        onClearSelectedEvents={onClearSelectedEvents}
        onClearStrategyFilter={onClearStrategyFilter}
        onClearTradeFilter={onClearTradeFilter}
        onChangeTickerFilter={onChangeTickerFilter}
      />
    );

    const overlayRegion = screen.getByRole('region', { name: /active chart rebalance markers/i });
    expect(overlayRegion).toHaveTextContent(/trend 21\/126d weekly/i);
    // Green/yellow/red Trend background shading legend across visible days + inline asset switcher
    expect(overlayRegion).toHaveTextContent(/trend shading \(vt\):/i);
    expect(overlayRegion).toHaveTextContent(/full \(33%\)/i);
    expect(overlayRegion).toHaveTextContent(/half \(33%\)/i);
    expect(overlayRegion).toHaveTextContent(/zero \(33%\)/i);
    expect(overlayRegion).toHaveTextContent(/2024-01-03/);
    expect(overlayRegion).toHaveTextContent(/2024-01-04/);

    const switcher = screen.getByRole('group', { name: /trend shading asset selector/i });
    await user.click(within(switcher).getByRole('button', { name: 'IBIT' }));
    expect(onChangeTickerFilter).toHaveBeenCalledWith('IBIT');
    await user.click(within(switcher).getByRole('button', { name: 'Portfolio' }));
    expect(onChangeTickerFilter).toHaveBeenCalledWith(null);

    await user.click(screen.getByRole('button', { name: /clear pinned rebalance 2024-01-03/i }));
    expect(onRemoveSelectedEvent).toHaveBeenCalledWith('2024-01-03');

    await user.click(screen.getByRole('button', { name: /clear all pinned rebalances/i }));
    expect(onClearSelectedEvents).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: /clear strategy overlay/i }));
    expect(onClearStrategyFilter).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: /clear trade filter/i }));
    expect(onClearTradeFilter).toHaveBeenCalledTimes(1);
  });

  it('renders the strategy filter pills inside the growth graph and toggles strategy selection', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();

    const { rerender } = render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
        strategyFilter={{
          options: [
            { strategy: 'Drift Band ±3%', count: 4 },
            { strategy: 'Trend 21/126d Weekly', count: 2 },
          ],
          totalEvents: 6,
          selected: null,
          onSelect,
        }}
      />
    );

    const filterGroup = screen.getByRole('group', { name: /filter rebalance events by strategy/i });
    expect(within(filterGroup).getByRole('button', { name: /all \(6\)/i })).toHaveAttribute(
      'aria-pressed',
      'true'
    );
    await user.click(within(filterGroup).getByRole('button', { name: /trend 21\/126d weekly \(2\)/i }));
    expect(onSelect).toHaveBeenLastCalledWith('Trend 21/126d Weekly');

    // Clicking the already-selected strategy pill clears it back to null
    rerender(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
        strategyFilter={{
          options: [
            { strategy: 'Drift Band ±3%', count: 4 },
            { strategy: 'Trend 21/126d Weekly', count: 2 },
          ],
          totalEvents: 6,
          selected: 'Trend 21/126d Weekly',
          onSelect,
        }}
      />
    );
    const activeBtn = within(filterGroup).getByRole('button', { name: /trend 21\/126d weekly \(2\)/i });
    expect(activeBtn).toHaveAttribute('aria-pressed', 'true');
    await user.click(activeBtn);
    expect(onSelect).toHaveBeenLastCalledWith(null);
  });

  it('keeps the Strategy bar and a greyed-out Trend shading switcher mounted when no filterable strategies are present', () => {
    render(
      <EquityChart
        data={makeView()}
        hidden={{}}
        onToggleSeries={vi.fn()}
        scale="linear"
        onChangeScale={vi.fn()}
        showRebalances
        onToggleRebalances={vi.fn()}
        strategyFilter={{
          options: [],
          totalEvents: 0,
          selected: null,
          onSelect: vi.fn(),
        }}
      />
    );

    const bar = screen.getByRole('region', { name: /active chart rebalance markers/i });
    expect(bar).toHaveTextContent(/strategy/i);
    expect(
      within(bar).queryByRole('group', { name: /filter rebalance events by strategy/i })
    ).not.toBeInTheDocument();

    const trendSwitcher = within(bar).getByRole('group', {
      name: /trend shading asset selector/i,
    });
    expect(within(trendSwitcher).getByRole('button', { name: 'Portfolio' })).toBeDisabled();
    expect(bar).toHaveTextContent(/trend shading/i);
  });
});
