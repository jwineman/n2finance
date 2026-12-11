import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import {
  BacktestWindowStrip,
  resolveChartStartLimiter,
  type VisibleSeriesStartBound,
} from './BacktestWindowStrip';

describe('resolveChartStartLimiter', () => {
  it('returns the newer visible series that clamps the shared synced chart window', () => {
    const visibleSeries: VisibleSeriesStartBound[] = [
      {
        startDate: '2020-10-19',
        limitingTicker: 'JAAA',
        seriesLabel: 'Slow & Steady ±3% rebalance',
        isFocused: false,
      },
      {
        startDate: '2014-09-17',
        limitingTicker: 'IBIT',
        seriesLabel: 'Basic Trend Following',
        isFocused: true,
      },
      {
        startDate: '2008-06-26',
        limitingTicker: 'VT',
        seriesLabel: 'Global Stock Market',
        isFocused: false,
      },
    ];

    expect(resolveChartStartLimiter('2014-09-17', visibleSeries, true)).toEqual({
      ticker: 'JAAA',
      startDate: '2020-10-19',
      seriesLabel: 'Slow & Steady ±3% rebalance',
    });
  });

  it('returns null when the focused portfolio already sets (or ties) the latest start date', () => {
    const visibleSeries: VisibleSeriesStartBound[] = [
      {
        startDate: '2020-10-19',
        limitingTicker: 'JAAA',
        seriesLabel: 'Slow & Steady ±3% rebalance',
        isFocused: true,
      },
      {
        startDate: '2020-10-19',
        limitingTicker: 'JAAA',
        seriesLabel: 'Other Portfolio',
        isFocused: false,
      },
      {
        startDate: '2014-09-17',
        limitingTicker: 'IBIT',
        seriesLabel: 'Basic Trend Following',
        isFocused: false,
      },
    ];

    expect(resolveChartStartLimiter('2020-10-19', visibleSeries, true)).toBeNull();
  });

  it('returns null when common-window start date syncing is disabled', () => {
    const visibleSeries: VisibleSeriesStartBound[] = [
      {
        startDate: '2020-10-19',
        limitingTicker: 'JAAA',
        seriesLabel: 'Slow & Steady ±3% rebalance',
        isFocused: false,
      },
      {
        startDate: '2014-09-17',
        limitingTicker: 'IBIT',
        seriesLabel: 'Basic Trend Following',
        isFocused: true,
      },
    ];

    expect(resolveChartStartLimiter('2014-09-17', visibleSeries, false)).toBeNull();
  });
});

describe('BacktestWindowStrip', () => {
  it('renders a Chart limited by badge when another visible series clamps the shared start date', () => {
    render(
      <BacktestWindowStrip
        startDate="2020-10-19"
        avgRfPct={3.19}
        historicalRfUsed
        limitingTicker="IBIT"
        focusedPortfolioLabel="Basic Trend Following"
        chartStartLimiter={{
          ticker: 'JAAA',
          startDate: '2020-10-19',
          seriesLabel: 'Slow & Steady ±3% rebalance',
        }}
        tickerCoverage={[
          {
            ticker: 'IBIT',
            proxy_ticker: 'BTC-USD',
            name: 'iShares Bitcoin Trust',
            first_date: '2014-09-17',
            last_date: '2026-12-04',
            total_rows: 3000,
            origin: 'cache',
          },
        ]}
        showPortfolioCoverage
      />
    );

    const limiterBadge = screen.getByText(/chart limited by:/i);
    expect(limiterBadge).toHaveTextContent(
      'Chart limited by: JAAA (2020) in Slow & Steady ±3% rebalance'
    );
    expect(screen.getByText(/youngest ticker:/i)).toHaveTextContent('Youngest ticker: IBIT (2014)');
    expect(screen.getByText(/hide newer series above to expand MAX/i)).toBeInTheDocument();
  });

  it('omits the Chart limited by badge when the selected portfolio itself sets the start date', () => {
    render(
      <BacktestWindowStrip
        startDate="2014-09-17"
        avgRfPct={1.95}
        historicalRfUsed
        limitingTicker="IBIT"
        focusedPortfolioLabel="Basic Trend Following"
        chartStartLimiter={null}
        tickerCoverage={[
          {
            ticker: 'IBIT',
            proxy_ticker: 'BTC-USD',
            name: 'iShares Bitcoin Trust',
            first_date: '2014-09-17',
            last_date: '2026-12-04',
            total_rows: 3000,
            origin: 'cache',
          },
        ]}
        showPortfolioCoverage
      />
    );

    expect(screen.queryByText(/chart limited by:/i)).not.toBeInTheDocument();
    expect(screen.getByText(/youngest ticker:/i)).toBeInTheDocument();
    expect(screen.getByText(/IBIT \(2014\)/)).toBeInTheDocument();
    expect(
      screen.getByText(/earliest price history sets the backtest start date/i)
    ).toBeInTheDocument();
  });
});
