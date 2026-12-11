import { describe, expect, it } from 'vitest';
import type { Portfolio } from '../types';
import { backtestKey, MAX_SAVED_PORTFOLIOS } from './portfolioStore';
import { prepopulateStarterBacktests } from './starterBacktests';

describe('prepopulateStarterBacktests', () => {
  it('populates the 4 starter portfolios in canonical order and selects Basic Trend Following by default', () => {
    const result = prepopulateStarterBacktests([], [], []);

    expect(result.portfolios.map((p) => p.name)).toEqual([
      'Slow & Steady',
      'Risk Adjusted Growth',
      'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
      'Basic Trend Following',
    ]);

    const blended = result.portfolios[2];
    expect(blended.slices).toHaveLength(2);
    expect(blended.slices[0]).toEqual({
      kind: 'portfolio',
      portfolio: result.portfolios[1],
      weight: 80,
    });
    expect(blended.slices[1]).toEqual({
      kind: 'portfolio',
      weight: 20,
      portfolio: {
        name: 'Basic Trend Following',
        slices: [
          { kind: 'ticker', symbol: 'VT', weight: 60 },
          { kind: 'ticker', symbol: 'GLDM', weight: 30 },
          { kind: 'ticker', symbol: 'IBIT', weight: 10 },
        ],
        strategies: [
          {
            kind: 'trend_following',
            name: 'Trend 21/126d Weekly',
            fast_lookback_days: 21,
            slow_lookback_days: 126,
            check_frequency: 'weekly',
            cash_ticker: null,
          },
          {
            kind: 'risk_parity',
            name: 'Risk Parity 63d Weekly',
            vol_lookback_days: 63,
            check_frequency: 'weekly',
          },
        ],
      },
    });
    expect(blended.strategies?.map((s) => s.name)).toEqual(['Drift Band ±3%']);

    const basicTrend = result.portfolios[3];
    expect(basicTrend.slices).toEqual([
      { kind: 'ticker', symbol: 'VT', weight: 60 },
      { kind: 'ticker', symbol: 'GLDM', weight: 30 },
      { kind: 'ticker', symbol: 'IBIT', weight: 10 },
    ]);
    expect(basicTrend.strategies?.map((s) => s.name)).toEqual([
      'Trend 21/126d Weekly',
      'Vol Target 15% 63d Weekly Breadth',
      'Risk Parity 63d Weekly',
    ]);

    expect(result.strategies.map((s) => s.name)).toEqual([
      'Drift Band ±3%',
      'Trend 21/126d Weekly',
      'Risk Parity 63d Weekly',
      'Vol Target 15% 63d Weekly Breadth',
      'DCA +$100 Weekly',
    ]);

    expect(result.backtests).toHaveLength(4);
    expect(result.backtests[0].overlay_strategies.map((s) => s.name)).toEqual(['Drift Band ±3%']);
    expect(result.backtests[1].overlay_strategies.map((s) => s.name)).toEqual(['Drift Band ±3%']);
    expect(result.backtests[2].overlay_strategies).toEqual([]);
    expect(result.backtests[3].overlay_strategies).toEqual([]);

    expect(result.selectedBacktestKey).toBe(backtestKey(result.backtests[3]));
  });

  it('reuses identical existing portfolios and strategies without creating duplicates', () => {
    const first = prepopulateStarterBacktests([], [], []);
    const second = prepopulateStarterBacktests(first.portfolios, first.strategies, first.backtests);

    expect(second.portfolios).toEqual(first.portfolios);
    expect(second.strategies).toEqual(first.strategies);
    expect(second.backtests).toEqual(first.backtests);
    expect(second.selectedBacktestKey).toBe(first.selectedBacktestKey);
  });

  it('prefers starter definitions over conflicting user portfolios by name or identical content while keeping unrelated user portfolios', () => {
    const staleBasicTrend: Portfolio = {
      name: 'basic trend following',
      slices: [
        { kind: 'ticker', symbol: 'VT', weight: 60 },
        { kind: 'ticker', symbol: 'USFR', weight: 15 },
        { kind: 'ticker', symbol: 'GLDM', weight: 15 },
        { kind: 'ticker', symbol: 'IBIT', weight: 10 },
      ],
    };
    const renamedSlowSteady: Portfolio = {
      name: 'My Renamed Slow Portfolio',
      slices: [
        { kind: 'ticker', symbol: 'JAAA', weight: 40 },
        { kind: 'ticker', symbol: 'CLSE', weight: 15 },
        { kind: 'ticker', symbol: 'DBMF', weight: 15 },
        { kind: 'ticker', symbol: 'BTAL', weight: 10 },
        { kind: 'ticker', symbol: 'GLDM', weight: 10 },
        { kind: 'ticker', symbol: 'SPMO', weight: 10 },
      ],
    };
    const unrelatedUserPortfolio: Portfolio = {
      name: 'My Custom Income',
      slices: [
        { kind: 'ticker', symbol: 'SCHD', weight: 70 },
        { kind: 'ticker', symbol: 'SGOV', weight: 30 },
      ],
    };

    const result = prepopulateStarterBacktests(
      [staleBasicTrend, renamedSlowSteady, unrelatedUserPortfolio],
      [],
      []
    );

    // No "Basic Trend Following 2" suffix, no duplicate Slow & Steady under user's old name
    expect(result.portfolios.map((p) => p.name)).toEqual([
      'Slow & Steady',
      'Risk Adjusted Growth',
      'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
      'Basic Trend Following',
      'My Custom Income',
    ]);

    // Stale Basic Trend Following was overwritten with the canonical 3-strategy config
    const basicTrend = result.portfolios[3];
    expect(basicTrend.slices).toEqual([
      { kind: 'ticker', symbol: 'VT', weight: 60 },
      { kind: 'ticker', symbol: 'GLDM', weight: 30 },
      { kind: 'ticker', symbol: 'IBIT', weight: 10 },
    ]);
    expect(basicTrend.strategies?.map((s) => s.name)).toEqual([
      'Trend 21/126d Weekly',
      'Vol Target 15% 63d Weekly Breadth',
      'Risk Parity 63d Weekly',
    ]);
  });

  it('keeps all 4 starter portfolios even when user localStorage is already at MAX_SAVED_PORTFOLIOS', () => {
    const fullUserPortfolios: Portfolio[] = Array.from({ length: MAX_SAVED_PORTFOLIOS }, (_, i) => ({
      name: `User Portfolio ${i + 1}`,
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 50 + i },
        { kind: 'ticker', symbol: 'BND', weight: 50 - i },
      ],
    }));

    const result = prepopulateStarterBacktests(fullUserPortfolios, [], []);

    expect(result.portfolios).toHaveLength(MAX_SAVED_PORTFOLIOS);
    expect(result.portfolios.slice(0, 4).map((p) => p.name)).toEqual([
      'Slow & Steady',
      'Risk Adjusted Growth',
      'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
      'Basic Trend Following',
    ]);
  });
});
