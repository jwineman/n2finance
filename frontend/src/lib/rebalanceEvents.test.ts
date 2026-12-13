import { describe, expect, it } from 'vitest';
import type { RebalanceEvent, StrategyTelemetryPoint } from '../types';
import {
  buildTrendRegimeBands,
  classifyEventPin,
  classifyStrategyVisualKind,
  extractRebalanceStrategyOptions,
  filterRebalanceEvents,
  filterRebalanceEventsByStrategy,
  formatRebalanceTriggersSummary,
} from './rebalanceEvents';

function makeEvent(date: string, triggers: RebalanceEvent['triggers']): RebalanceEvent {
  return {
    date,
    portfolio_value: 10500,
    triggers,
    weights_before: { VTI: 65, BND: 35 },
    weights_after: { VTI: 60, BND: 40 },
  };
}

describe('rebalanceEvents helpers', () => {
  it('extracts distinct strategy filter options ordered by portfolio strategies and resolves single drift band name', () => {
    const events: RebalanceEvent[] = [
      makeEvent('2024-01-10', [
        { kind: 'signal', strategy: 'Trend 21/126d Weekly' },
        { kind: 'signal', strategy: 'Trend 21/126d Weekly' }, // duplicate trigger same day counts once
      ]),
      makeEvent('2024-02-05', [
        { kind: 'drift_band', ticker: 'VTI', drift_pct: 3.4 },
        { kind: 'signal', strategy: 'Risk Parity 63d Weekly' },
      ]),
      makeEvent('2024-03-01', [{ kind: 'calendar', strategy: 'Rebalance Monthly', drift_pct: 1.2 }]),
      makeEvent('2024-03-15', [{ kind: 'drift_band', ticker: 'BND', drift_pct: -3.1 }]),
    ];

    const options = extractRebalanceStrategyOptions(events, [
      'Risk Parity 63d Weekly',
      'Trend 21/126d Weekly',
      'Drift Band ±3%',
      'Rebalance Monthly',
    ]);

    expect(options).toEqual([
      { strategy: 'Risk Parity 63d Weekly', count: 1 },
      { strategy: 'Trend 21/126d Weekly', count: 1 },
      { strategy: 'Drift Band ±3%', count: 2 },
      { strategy: 'Rebalance Monthly', count: 1 },
    ]);
  });

  it('falls back to "Drift Band" when portfolio strategies omit or have multiple drift-band names', () => {
    const events: RebalanceEvent[] = [
      makeEvent('2024-01-10', [{ kind: 'drift_band', ticker: 'VTI', drift_pct: 3.5 }]),
    ];

    expect(extractRebalanceStrategyOptions(events)).toEqual([
      { strategy: 'Drift Band', count: 1 },
    ]);
    expect(
      extractRebalanceStrategyOptions(events, ['Drift Band ±3%', 'Drift Band ±5%'])
    ).toEqual([{ strategy: 'Drift Band', count: 1 }]);
  });

  it('filters rebalance events by selected strategy while preserving multi-trigger matches', () => {
    const ev1 = makeEvent('2024-01-10', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]);
    const ev2 = makeEvent('2024-02-05', [
      { kind: 'drift_band', ticker: 'VTI', drift_pct: 3.4 },
      { kind: 'signal', strategy: 'Trend 21/126d Weekly' },
    ]);
    const ev3 = makeEvent('2024-03-01', [{ kind: 'drift_band', ticker: 'BND', drift_pct: -3.2 }]);
    const events = [ev1, ev2, ev3];
    const portfolioStrategies = ['Drift Band ±3%', 'Trend 21/126d Weekly'];

    expect(filterRebalanceEventsByStrategy(events, null, portfolioStrategies)).toEqual(events);
    expect(
      filterRebalanceEventsByStrategy(events, 'Trend 21/126d Weekly', portfolioStrategies)
    ).toEqual([ev1, ev2]);
    expect(
      filterRebalanceEventsByStrategy(events, 'Drift Band ±3%', portfolioStrategies)
    ).toEqual([ev2, ev3]);
  });

  it('formats a concise summary of triggers for chart callouts', () => {
    expect(
      formatRebalanceTriggersSummary(
        [
          { kind: 'drift_band', ticker: 'VTI', drift_pct: 3.4 },
          { kind: 'signal', strategy: 'Trend 21/126d Weekly' },
        ],
        ['Drift Band ±3%', 'Trend 21/126d Weekly']
      )
    ).toBe('VTI +3.40% · Trend 21/126d Weekly');
  });

  it('classifies continuous, trend, and discrete strategies cleanly for chart visualization', () => {
    expect(classifyStrategyVisualKind('Vol Target 15% 63d 2x Weekly Breadth')).toBe('vol_targeting');
    expect(classifyStrategyVisualKind('Risk Parity 63d Weekly')).toBe('risk_parity');
    expect(classifyStrategyVisualKind('Trend 21/126d Weekly')).toBe('trend_following');
    expect(classifyStrategyVisualKind('Drift Band ±3%')).toBe('discrete');
    expect(classifyStrategyVisualKind(null)).toBe('discrete');

    // Structured StrategyMeta from Rust overrides display-name heuristics for arbitrary custom names
    const customMeta = [
      { name: 'My Custom Momentum Filter', kind: 'trend_following' as const },
      { name: 'Steady Risk Scaling', kind: 'volatility_targeting' as const },
      { name: 'Equal Risk Weights', kind: 'risk_parity' as const },
      { name: 'Custom Band', kind: 'drift_band_rebalance' as const },
    ];
    expect(classifyStrategyVisualKind('My Custom Momentum Filter', customMeta)).toBe(
      'trend_following'
    );
    expect(classifyStrategyVisualKind('Steady Risk Scaling', customMeta)).toBe('vol_targeting');
    expect(classifyStrategyVisualKind('Equal Risk Weights', customMeta)).toBe('risk_parity');
    expect(classifyStrategyVisualKind('Custom Band', customMeta)).toBe('discrete');
  });

  it('filters rebalance events by net Buy/Sell direction and by per-ticker BUY/SELL trades', () => {
    const netBuy: RebalanceEvent = {
      ...makeEvent('2024-01-10', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]),
      trades: [{ ticker: 'IBIT', side: 'buy', shares: 10, dollar_amount: 1000, price: 100 }],
    };
    const netSell: RebalanceEvent = {
      ...makeEvent('2024-02-10', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]),
      trades: [{ ticker: 'IBIT', side: 'sell', shares: 10, dollar_amount: 1000, price: 100 }],
    };
    const cashNeutral: RebalanceEvent = {
      ...makeEvent('2024-03-10', [{ kind: 'drift_band', ticker: 'VT', drift_pct: 3.5 }]),
      trades: [
        { ticker: 'VT', side: 'sell', shares: 5, dollar_amount: 500, price: 100 },
        { ticker: 'IBIT', side: 'buy', shares: 5, dollar_amount: 500, price: 100 },
      ],
    };
    const events = [netBuy, netSell, cashNeutral];

    // All tickers + Buys -> net risk-on buy from cash only
    expect(
      filterRebalanceEvents(events, { strategy: null, tradeSide: 'buy', ticker: null })
    ).toEqual([netBuy]);
    // All tickers + Sells -> net risk-off sell to cash only
    expect(
      filterRebalanceEvents(events, { strategy: null, tradeSide: 'sell', ticker: null })
    ).toEqual([netSell]);
    // Specific ticker (IBIT) + Buys -> includes both netBuy and cashNeutral (both bought IBIT)
    expect(
      filterRebalanceEvents(events, { strategy: null, tradeSide: 'buy', ticker: 'IBIT' })
    ).toEqual([netBuy, cashNeutral]);
    // Specific ticker (VT) + Sells -> cashNeutral sold VT
    expect(
      filterRebalanceEvents(events, { strategy: null, tradeSide: 'sell', ticker: 'VT' })
    ).toEqual([cashNeutral]);
  });

  it('classifies pinned events into green/yellow/red tones for Buy, Sell, and Trend ending allocations', () => {
    const telemetry: StrategyTelemetryPoint[] = [
      {
        date: '2024-01-02',
        gross_exposure_pct: 100,
        trend_exposure: 1.0,
        ticker_trend_exposure: { VT: 1.0, IBIT: 1.0 },
        weights: { VT: 60, IBIT: 40 },
      },
      {
        date: '2024-01-04',
        gross_exposure_pct: 50,
        trend_exposure: 0.5,
        ticker_trend_exposure: { VT: 1.0, IBIT: 0.0 },
        weights: { VT: 50, CASH: 50 },
      },
      {
        date: '2024-01-08',
        gross_exposure_pct: 0,
        trend_exposure: 0.0,
        ticker_trend_exposure: { VT: 0.0, IBIT: 0.0 },
        weights: { CASH: 100 },
      },
    ];
    const evFull: RebalanceEvent = {
      ...makeEvent('2024-01-02', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]),
      trades: [{ ticker: 'IBIT', side: 'buy', shares: 10, dollar_amount: 1000, price: 100 }],
    };
    const evHalf: RebalanceEvent = {
      ...makeEvent('2024-01-04', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]),
      trades: [{ ticker: 'IBIT', side: 'sell', shares: 10, dollar_amount: 1000, price: 100 }],
    };
    const evZero: RebalanceEvent = {
      ...makeEvent('2024-01-08', [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }]),
      weights_after: { CASH: 100 },
      trades: [{ ticker: 'VT', side: 'sell', shares: 50, dollar_amount: 5000, price: 100 }],
    };

    const trendFilter = { strategy: 'Trend 21/126d Weekly', tradeSide: 'all' as const, ticker: null };
    expect(classifyEventPin(evFull, trendFilter, telemetry)).toEqual({
      tone: 'green',
      outcomeLabel: 'Full',
    });
    expect(classifyEventPin(evHalf, trendFilter, telemetry)).toEqual({
      tone: 'yellow',
      outcomeLabel: 'Half',
    });
    expect(classifyEventPin(evZero, trendFilter, telemetry)).toEqual({
      tone: 'red',
      outcomeLabel: 'Zero',
    });

    // Per-ticker Trend filter uses that ticker's exact ending exposure (IBIT ended at 0.0 on 2024-01-04 -> red/Zero)
    expect(
      classifyEventPin(
        evHalf,
        { strategy: 'Trend 21/126d Weekly', tradeSide: 'all', ticker: 'IBIT' },
        telemetry
      )
    ).toEqual({ tone: 'red', outcomeLabel: 'Zero' });

    // Buy / Sell filters color green / red
    expect(
      classifyEventPin(evFull, { strategy: null, tradeSide: 'buy', ticker: null }, telemetry)
    ).toEqual({ tone: 'green', outcomeLabel: 'Buy' });
    expect(
      classifyEventPin(evHalf, { strategy: null, tradeSide: 'sell', ticker: null }, telemetry)
    ).toEqual({ tone: 'red', outcomeLabel: 'Sell' });
  });

  it('builds contiguous green/yellow/red trend shading bands across visible dates for portfolio or ticker', () => {
    const telemetry: StrategyTelemetryPoint[] = [
      {
        date: '2024-01-02',
        gross_exposure_pct: 100,
        trend_exposure: 1.0,
        ticker_trend_exposure: { VT: 1.0, IBIT: 1.0 },
        weights: { VT: 60, IBIT: 40 },
      },
      {
        date: '2024-01-04',
        gross_exposure_pct: 50,
        trend_exposure: 0.5,
        ticker_trend_exposure: { VT: 1.0, IBIT: 0.0 },
        weights: { VT: 50, CASH: 50 },
      },
      {
        date: '2024-01-08',
        gross_exposure_pct: 0,
        trend_exposure: 0.0,
        ticker_trend_exposure: { VT: 0.0, IBIT: 0.0 },
        weights: { CASH: 100 },
      },
    ];
    const visibleDates = ['2024-01-02', '2024-01-03', '2024-01-04', '2024-01-05', '2024-01-08'];

    const portfolioBands = buildTrendRegimeBands(telemetry, visibleDates, null);
    expect(portfolioBands.bands).toEqual([
      { startDate: '2024-01-02', endDate: '2024-01-04', regime: 'full', days: 2 },
      { startDate: '2024-01-04', endDate: '2024-01-08', regime: 'half', days: 2 },
      { startDate: '2024-01-08', endDate: '2024-01-08', regime: 'cash', days: 1 },
    ]);
    expect(portfolioBands.fullPct).toBe(40);
    expect(portfolioBands.halfPct).toBe(40);
    expect(portfolioBands.cashPct).toBe(20);

    // Per-ticker shading uses IBIT's exact exposure (full on Jan 2-3, cash from Jan 4 onward)
    const ibitBands = buildTrendRegimeBands(telemetry, visibleDates, 'IBIT');
    expect(ibitBands.bands).toEqual([
      { startDate: '2024-01-02', endDate: '2024-01-04', regime: 'full', days: 2 },
      { startDate: '2024-01-04', endDate: '2024-01-08', regime: 'cash', days: 3 },
    ]);
    expect(ibitBands.fullPct).toBe(40);
    expect(ibitBands.halfPct).toBe(0);
    expect(ibitBands.cashPct).toBe(60);

    // Zoomed-in window starting mid-regime inherits the latest prior telemetry snapshot
    const zoomed = buildTrendRegimeBands(telemetry, ['2024-01-05', '2024-01-08'], null);
    expect(zoomed.bands).toEqual([
      { startDate: '2024-01-05', endDate: '2024-01-08', regime: 'half', days: 1 },
      { startDate: '2024-01-08', endDate: '2024-01-08', regime: 'cash', days: 1 },
    ]);
  });
});
