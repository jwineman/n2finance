import { describe, expect, it } from 'vitest';
import {
  computeNettedTaxSummary,
  DEFAULT_LONG_TERM_TAX_PCT,
  DEFAULT_SHORT_TERM_TAX_PCT,
  estimateEventTaxImpact,
  summarizePortfolioTaxes,
} from './taxEstimate';

describe('taxEstimate', () => {
  it('uses 32% short-term and 15% long-term defaults and computes exact tax on positive gains', () => {
    expect(DEFAULT_SHORT_TERM_TAX_PCT).toBe(32);
    expect(DEFAULT_LONG_TERM_TAX_PCT).toBe(15);

    const summary = computeNettedTaxSummary(1000, 2000, 32, 15);
    expect(summary.taxableShortTerm).toBe(1000);
    expect(summary.taxableLongTerm).toBe(2000);
    expect(summary.estimatedTax).toBeCloseTo(620, 6); // 320 + 300
    expect(summary.effectiveRatePct).toBeCloseTo((620 / 3000) * 100, 4);
  });

  it('nets short-term losses against long-term gains (and vice versa) and floors tax at $0 on net losses', () => {
    // -$500 ST loss offsets +$2,000 LT gain -> $1,500 taxable LT @ 15% = $225
    const stLoss = computeNettedTaxSummary(-500, 2000, 32, 15);
    expect(stLoss.taxableShortTerm).toBe(0);
    expect(stLoss.taxableLongTerm).toBe(1500);
    expect(stLoss.estimatedTax).toBeCloseTo(225, 6);

    // -$400 LT loss offsets +$1,000 ST gain -> $600 taxable ST @ 32% = $192
    const ltLoss = computeNettedTaxSummary(1000, -400, 32, 15);
    expect(ltLoss.taxableShortTerm).toBe(600);
    expect(ltLoss.taxableLongTerm).toBe(0);
    expect(ltLoss.estimatedTax).toBeCloseTo(192, 6);

    // Overall net loss -> $0 tax owed
    const netLoss = computeNettedTaxSummary(-1200, 400, 32, 15);
    expect(netLoss.estimatedTax).toBe(0);
    expect(netLoss.netRealizedGain).toBe(-800);
    expect(netLoss.effectiveRatePct).toBeNull();
  });

  it('switches cleanly between FIFO and HIFO totals over the uncapped realized_gains list', () => {
    const realized = [
      {
        date: '2023-06-01',
        fifo: { short_term: 1000, long_term: 0 },
        hifo: { short_term: 200, long_term: 0 },
      },
      {
        date: '2024-06-01',
        fifo: { short_term: 0, long_term: 2000 },
        hifo: { short_term: -100, long_term: 800 },
      },
    ];

    const fifo = summarizePortfolioTaxes(realized, [], 'fifo', 32, 15);
    const hifo = summarizePortfolioTaxes(realized, [], 'hifo', 32, 15);

    expect(fifo.estimatedTax).toBeCloseTo(620, 6); // 1000*0.32 + 2000*0.15
    expect(hifo.estimatedTax).toBeCloseTo(152, 6); // 100*0.32 + 800*0.15
    expect(estimateEventTaxImpact({ short_term: -100, long_term: 800 }, 32, 15)).toBeCloseTo(
      88,
      6
    );
  });
});
