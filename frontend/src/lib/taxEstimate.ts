import type {
  DailyRealizedGains,
  LotMethod,
  RealizedGain,
  RebalanceEvent,
  TaxLotRealization,
} from '../types';

export const DEFAULT_SHORT_TERM_TAX_PCT = 32;
export const DEFAULT_LONG_TERM_TAX_PCT = 15;
export const DEFAULT_DIVIDEND_TAX_PCT = 15;

export interface TaxSettings {
  readonly lotMethod: LotMethod;
  readonly shortTermRatePct: number;
  readonly longTermRatePct: number;
}

export interface TaxEstimateInputs {
  readonly lotMethod: LotMethod;
  readonly shortTermRateInput: string;
  readonly longTermRateInput: string;
}

export const DEFAULT_TAX_INPUTS: TaxEstimateInputs = {
  lotMethod: 'fifo',
  shortTermRateInput: String(DEFAULT_SHORT_TERM_TAX_PCT),
  longTermRateInput: String(DEFAULT_LONG_TERM_TAX_PCT),
};

export function parseTaxSettings(inputs: TaxEstimateInputs): TaxSettings {
  const st = parseFloat(inputs.shortTermRateInput);
  const lt = parseFloat(inputs.longTermRateInput);
  return {
    lotMethod: inputs.lotMethod,
    shortTermRatePct: Number.isFinite(st) && st >= 0 ? Math.min(st, 100) : 0,
    longTermRatePct: Number.isFinite(lt) && lt >= 0 ? Math.min(lt, 100) : 0,
  };
}

export interface TaxSummary {
  shortTermGain: number;
  longTermGain: number;
  netRealizedGain: number;
  taxableShortTerm: number;
  taxableLongTerm: number;
  estimatedTax: number;
  effectiveRatePct: number | null;
}

function clampRate(pct: number): number {
  if (!Number.isFinite(pct) || pct <= 0) return 0;
  return Math.min(pct, 100) / 100;
}

/**
 * Selects the FIFO or HIFO realized gain bucket from a paired realization record.
 */
export function selectLotGain(
  realization: TaxLotRealization | undefined,
  method: LotMethod
): RealizedGain {
  if (!realization) return { short_term: 0, long_term: 0 };
  return method === 'hifo' ? realization.hifo : realization.fifo;
}

/**
 * Computes IRS-style ST/LT netted tax burden for a given short-term and long-term dollar gain pair:
 * - Net losses in one bucket offset net gains in the other bucket dollar-for-dollar before applying
 *   the remaining positive bucket's tax rate.
 * - If combined net realized gains are <= 0, estimated tax is $0 (loss carryforward).
 */
export function computeNettedTaxSummary(
  shortTermGain: number,
  longTermGain: number,
  shortTermRatePct: number,
  longTermRatePct: number
): TaxSummary {
  const stRate = clampRate(shortTermRatePct);
  const ltRate = clampRate(longTermRatePct);
  const netRealizedGain = shortTermGain + longTermGain;

  let taxableShortTerm = 0;
  let taxableLongTerm = 0;

  if (shortTermGain >= 0 && longTermGain >= 0) {
    taxableShortTerm = shortTermGain;
    taxableLongTerm = longTermGain;
  } else if (shortTermGain < 0 && longTermGain > 0) {
    taxableLongTerm = Math.max(0, longTermGain + shortTermGain);
  } else if (longTermGain < 0 && shortTermGain > 0) {
    taxableShortTerm = Math.max(0, shortTermGain + longTermGain);
  }

  const estimatedTax = taxableShortTerm * stRate + taxableLongTerm * ltRate;
  const effectiveRatePct =
    netRealizedGain > 1e-6 ? (estimatedTax / netRealizedGain) * 100 : null;

  return {
    shortTermGain,
    longTermGain,
    netRealizedGain,
    taxableShortTerm,
    taxableLongTerm,
    estimatedTax,
    effectiveRatePct,
  };
}

/**
 * Computes the signed estimated tax impact of a single rebalance event (negative = tax loss offset).
 */
export function estimateEventTaxImpact(
  gain: RealizedGain,
  shortTermRatePct: number,
  longTermRatePct: number
): number {
  const stRate = clampRate(shortTermRatePct);
  const ltRate = clampRate(longTermRatePct);
  return gain.short_term * stRate + gain.long_term * ltRate;
}

/**
 * Aggregates ST/LT realized gains over the active timeframe from uncapped `realized_gains`
 * (falling back to `rebalance_events` when `realized_gains` is absent).
 */
export function summarizePortfolioTaxes(
  realizedGains: readonly DailyRealizedGains[] | undefined,
  rebalanceEvents: readonly RebalanceEvent[],
  method: LotMethod,
  shortTermRatePct: number,
  longTermRatePct: number
): TaxSummary {
  let stTotal = 0;
  let ltTotal = 0;

  if (realizedGains && realizedGains.length > 0) {
    for (const entry of realizedGains) {
      const g = method === 'hifo' ? entry.hifo : entry.fifo;
      stTotal += g.short_term;
      ltTotal += g.long_term;
    }
  } else {
    for (const ev of rebalanceEvents) {
      const g = selectLotGain(ev.realized_gains, method);
      stTotal += g.short_term;
      ltTotal += g.long_term;
    }
  }

  return computeNettedTaxSummary(stTotal, ltTotal, shortTermRatePct, longTermRatePct);
}
