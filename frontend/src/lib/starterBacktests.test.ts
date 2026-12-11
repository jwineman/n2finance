import { describe, expect, it } from 'vitest';
import { backtestKey } from './portfolioStore';
import { prepopulateStarterBacktests } from './starterBacktests';

describe('prepopulateStarterBacktests', () => {
  it('populates the 4 starter portfolios, strategies, backtests, and selects the 80/20 blend by default', () => {
    const result = prepopulateStarterBacktests([], [], []);

    expect(result.portfolios.map((p) => p.name)).toEqual([
      'Slow & Steady',
      'Risk Adjusted Growth',
      'Basic Trend Following',
      'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
    ]);

    const basicTrend = result.portfolios[2];
    expect(basicTrend.slices).toEqual([
      { kind: 'ticker', symbol: 'VT', weight: 60 },
      { kind: 'ticker', symbol: 'GLDM', weight: 30 },
      { kind: 'ticker', symbol: 'IBIT', weight: 10 },
    ]);
    expect(basicTrend.strategies?.map((s) => s.name)).toEqual([
      'Trend 21/126d Weekly',
      'Risk Parity 63d Weekly',
    ]);

    const blended = result.portfolios[3];
    expect(blended.slices).toEqual([
      { kind: 'portfolio', portfolio: result.portfolios[1], weight: 80 },
      { kind: 'portfolio', portfolio: result.portfolios[2], weight: 20 },
    ]);
    expect(blended.strategies?.map((s) => s.name)).toEqual(['Drift Band ±3%']);

    expect(result.strategies.map((s) => s.name)).toEqual([
      'Drift Band ±3%',
      'Trend 21/126d Weekly',
      'Risk Parity 63d Weekly',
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
});
