import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import type { PerformanceMetrics, RiskFreeRate } from '../types';
import { parseChartUrlState } from './chartUrlState';
import { computePortfolioLeafAllocations } from './domain/portfolio';
import { computeNettedTaxSummary } from './taxEstimate';
import {
  isValidTickerSymbol,
  normalizeTickerSymbol,
  parseOnChainTickerInput,
} from './tickerSymbol';
import { computeMetricsFromValues, computeXirr } from './view/quantMetrics';

interface ParityFixtures {
  quant_metrics: Array<{
    name: string;
    dates: string[];
    values: number[];
    daily_rf_pcts: number[];
    daily_div_yields: number[];
    expected_metrics: PerformanceMetrics;
    expected_drawdowns: number[];
  }>;
  xirr: Array<{
    name: string;
    cashflows: Array<[string, number]>;
    end_date: string;
    ending_value: number;
    expected_xirr: number | null;
  }>;
  tax_netting: Array<{
    name: string;
    short_term_gain: number;
    long_term_gain: number;
    short_term_rate_pct: number;
    long_term_rate_pct: number;
    expected_estimated_tax: number;
  }>;
  tickers: Array<{
    input: string;
    expected_valid: boolean;
    expected_normalized: string | null;
    expected_onchain_network: string | null;
    expected_onchain_address: string | null;
  }>;
  share_urls: Array<{
    name: string;
    search: string;
    expected_benchmarks: string[];
    expected_scale: 'linear' | 'log';
    expected_start_date: string | null;
    expected_end_date: string | null;
    expected_portfolios: Array<{
      name: string;
      display_name: string;
      initial_capital: number;
      risk_free_rate: RiskFreeRate;
      leaf_tickers: string[];
    }>;
  }>;
}

const fixturesPath = resolve(__dirname, '../../../core/tests/fixtures/parity_vectors.json');
const fixtures: ParityFixtures = JSON.parse(readFileSync(fixturesPath, 'utf8'));

describe('Rust <-> TypeScript cross-language parity', () => {
  it('matches Rust compute_metrics_with_rf and annualized_dividend_yield across all golden vectors', () => {
    for (const tc of fixtures.quant_metrics) {
      const result = computeMetricsFromValues(
        tc.dates,
        tc.values,
        0,
        tc.daily_rf_pcts,
        tc.daily_div_yields
      );
      expect(result, tc.name).not.toBeNull();
      const { metrics, drawdowns } = result!;
      expect(metrics.cagr, `${tc.name}.cagr`).toBeCloseTo(tc.expected_metrics.cagr, 10);
      expect(metrics.annualized_volatility, `${tc.name}.vol`).toBeCloseTo(
        tc.expected_metrics.annualized_volatility,
        10
      );
      expect(metrics.dividend_yield ?? 0, `${tc.name}.div`).toBeCloseTo(
        tc.expected_metrics.dividend_yield ?? 0,
        10
      );
      expect(metrics.max_drawdown, `${tc.name}.max_dd`).toBeCloseTo(
        tc.expected_metrics.max_drawdown,
        10
      );
      expect(metrics.max_drawdown_peak_date, `${tc.name}.peak`).toBe(
        tc.expected_metrics.max_drawdown_peak_date
      );
      expect(metrics.max_drawdown_trough_date, `${tc.name}.trough`).toBe(
        tc.expected_metrics.max_drawdown_trough_date
      );
      expect(metrics.sharpe_ratio, `${tc.name}.sharpe`).toBeCloseTo(
        tc.expected_metrics.sharpe_ratio,
        10
      );
      expect(metrics.total_return, `${tc.name}.total_return`).toBeCloseTo(
        tc.expected_metrics.total_return,
        10
      );
      expect(metrics.final_value, `${tc.name}.final_value`).toBeCloseTo(
        tc.expected_metrics.final_value,
        10
      );
      expect(metrics.best_day, `${tc.name}.best_day`).toBeCloseTo(tc.expected_metrics.best_day, 10);
      expect(metrics.worst_day, `${tc.name}.worst_day`).toBeCloseTo(
        tc.expected_metrics.worst_day,
        10
      );
      expect(drawdowns.length, `${tc.name}.drawdowns.length`).toBe(tc.expected_drawdowns.length);
      for (let i = 0; i < drawdowns.length; i += 1) {
        expect(drawdowns[i], `${tc.name}.drawdowns[${i}]`).toBeCloseTo(
          tc.expected_drawdowns[i],
          10
        );
      }
    }
  });

  it('matches Rust compute_xirr across contributions, withdrawals, and rebounds', () => {
    for (const tc of fixtures.xirr) {
      const actual = computeXirr(tc.cashflows, tc.end_date, tc.ending_value);
      if (tc.expected_xirr === null) {
        expect(actual, tc.name).toBeNull();
      } else {
        expect(actual, tc.name).not.toBeNull();
        expect(actual!, tc.name).toBeCloseTo(tc.expected_xirr, 7);
      }
    }
  });

  it('matches Rust AnnualTaxTracker IRS ST/LT cross-bucket netting', () => {
    for (const tc of fixtures.tax_netting) {
      const summary = computeNettedTaxSummary(
        tc.short_term_gain,
        tc.long_term_gain,
        tc.short_term_rate_pct,
        tc.long_term_rate_pct
      );
      expect(summary.estimatedTax, tc.name).toBeCloseTo(tc.expected_estimated_tax, 6);
    }
  });

  it('matches Rust normalize_ticker and parse_onchain_input across tickers, aliases, and explorer URLs', () => {
    for (const tc of fixtures.tickers) {
      expect(isValidTickerSymbol(tc.input), `valid(${tc.input})`).toBe(tc.expected_valid);
      if (tc.expected_valid && tc.expected_normalized !== null) {
        expect(normalizeTickerSymbol(tc.input), `norm(${tc.input})`).toBe(tc.expected_normalized);
      }
      const parsedOnChain = parseOnChainTickerInput(tc.input);
      if (tc.expected_onchain_network === null) {
        expect(parsedOnChain, `onchain(${tc.input})`).toBeNull();
      } else {
        expect(parsedOnChain, `onchain(${tc.input})`).not.toBeNull();
        expect(parsedOnChain!.network, `network(${tc.input})`).toBe(tc.expected_onchain_network);
        expect(parsedOnChain!.address, `address(${tc.input})`).toBe(tc.expected_onchain_address);
      }
    }
  });

  it('matches Rust ChartQuery::parse across compressed ?d= share URLs', () => {
    for (const tc of fixtures.share_urls) {
      const parsed = parseChartUrlState(tc.search);
      expect(parsed.scale, `${tc.name}.scale`).toBe(tc.expected_scale);
      expect(parsed.startDate, `${tc.name}.startDate`).toBe(tc.expected_start_date);
      expect(parsed.endDate, `${tc.name}.endDate`).toBe(tc.expected_end_date);
      expect(parsed.benchmarkTickers, `${tc.name}.benchmarks`).toEqual(tc.expected_benchmarks);
      expect(parsed.portfolios.length, `${tc.name}.portfolios.length`).toBe(
        tc.expected_portfolios.length
      );

      for (let i = 0; i < tc.expected_portfolios.length; i += 1) {
        const expected = tc.expected_portfolios[i];
        const actual = parsed.portfolios[i];
        expect(actual.name, `${tc.name}.p[${i}].name`).toBe(expected.name);
        expect(actual.initial_capital, `${tc.name}.p[${i}].ic`).toBe(expected.initial_capital);
        expect(actual.risk_free_rate, `${tc.name}.p[${i}].rf`).toEqual(expected.risk_free_rate);

        const actualLeafTickers = actual.portfolio
          ? computePortfolioLeafAllocations(actual.portfolio).map((a) => a.ticker)
          : actual.allocations.map((a) => a.ticker);
        expect([...actualLeafTickers].sort(), `${tc.name}.p[${i}].tickers`).toEqual(
          [...expected.leaf_tickers].sort()
        );
      }
    }
  });
});
