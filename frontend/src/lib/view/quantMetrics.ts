import type { PerformanceMetrics } from '../../types';

/**
 * Isolated client-side quant math for interactive date-window rebasing (YTD / 1Y / 3Y / 5Y / custom
 * slider) without round-tripping to the Worker. Formulas mirror `core/src/backtest/metrics.rs`.
 */

export function calendarDaysBetween(startDate: string, endDate: string): number {
  const startMs = Date.parse(`${startDate}T00:00:00Z`);
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return Number.POSITIVE_INFINITY;
  return Math.round((endMs - startMs) / 86_400_000);
}

export function calendarYearsBetween(startDate: string, endDate: string): number {
  const startMs = Date.parse(`${startDate}T00:00:00Z`);
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return 1 / 365.25;
  const days = Math.max(1, Math.round((endMs - startMs) / 86_400_000));
  return days / 365.25;
}

export function computeMetricsFromValues(
  dates: readonly string[],
  values: readonly number[],
  fallbackRiskFreeRatePct: number,
  dailyRfPcts?: readonly (number | undefined)[],
  dailyDivYields?: readonly (number | undefined)[]
): { metrics: PerformanceMetrics; drawdowns: number[] } | null {
  if (dates.length < 2 || values.length !== dates.length) return null;
  const startVal = values[0];
  const endVal = values[values.length - 1];
  if (!Number.isFinite(startVal) || startVal <= 0 || !Number.isFinite(endVal)) return null;

  const startDate = dates[0];
  const endDate = dates[dates.length - 1];
  const totalReturn = endVal / startVal - 1;
  const years = calendarYearsBetween(startDate, endDate);
  const cagr = endVal > 0 ? (endVal / startVal) ** (1 / years) - 1 : -1;

  const dailyReturns: number[] = [];
  const excessReturns: number[] = [];
  let bestDay = -Infinity;
  let worstDay = Infinity;
  for (let i = 1; i < values.length; i++) {
    const r = values[i] / values[i - 1] - 1;
    const rawRf = dailyRfPcts?.[i - 1];
    const rfPct =
      typeof rawRf === 'number' && Number.isFinite(rawRf) ? rawRf : fallbackRiskFreeRatePct;
    const rfDaily = rfPct / 100 / 252;
    if (r > bestDay) bestDay = r;
    if (r < worstDay) worstDay = r;
    dailyReturns.push(r);
    excessReturns.push(r - rfDaily);
  }

  const n = dailyReturns.length;
  const meanDaily = dailyReturns.reduce((acc, r) => acc + r, 0) / n;
  const variance =
    n > 1
      ? dailyReturns.reduce((acc, r) => acc + (r - meanDaily) ** 2, 0) / (n - 1)
      : 0;
  const dailyStd = Math.sqrt(variance);
  const annualizedVolatility = dailyStd * Math.sqrt(252);

  const meanExcess = excessReturns.reduce((acc, e) => acc + e, 0) / n;
  const excessVariance =
    n > 1
      ? excessReturns.reduce((acc, e) => acc + (e - meanExcess) ** 2, 0) / (n - 1)
      : 0;
  const excessStd = Math.sqrt(excessVariance);
  const sharpeRatio = excessStd > 1e-12 ? (meanExcess / excessStd) * Math.sqrt(252) : 0;

  let peakVal = startVal;
  let peakDate = startDate;
  let maxDd = 0;
  let maxDdPeakDate = startDate;
  let maxDdTroughDate = startDate;
  const drawdowns: number[] = [];

  for (let i = 0; i < values.length; i++) {
    const val = values[i];
    if (val > peakVal) {
      peakVal = val;
      peakDate = dates[i];
    }
    const dd = val / peakVal - 1;
    drawdowns.push(dd);
    if (dd < maxDd) {
      maxDd = dd;
      maxDdPeakDate = peakDate;
      maxDdTroughDate = dates[i];
    }
  }

  let totalDivYield = 0;
  if (dailyDivYields) {
    for (let i = 1; i < values.length; i++) {
      const y = dailyDivYields[i];
      if (typeof y === 'number' && Number.isFinite(y) && y > 0) {
        totalDivYield += y;
      }
    }
  }
  const dividendYield = totalDivYield / years;

  return {
    metrics: {
      cagr,
      annualized_volatility: annualizedVolatility,
      dividend_yield: dividendYield,
      max_drawdown: maxDd,
      max_drawdown_peak_date: maxDdPeakDate,
      max_drawdown_trough_date: maxDdTroughDate,
      sharpe_ratio: sharpeRatio,
      total_return: totalReturn,
      final_value: endVal,
      best_day: bestDay,
      worst_day: worstDay,
    },
    drawdowns,
  };
}

export function computeXirr(
  cashflows: ReadonlyArray<readonly [string, number]>,
  endDate: string,
  endingValue: number
): number | null {
  if (cashflows.length === 0 || !Number.isFinite(endingValue) || endingValue < 0) {
    return null;
  }
  const endMs = Date.parse(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(endMs)) return null;

  const terms: Array<readonly [number, number]> = [];
  for (const [dateStr, flow] of cashflows) {
    if (!Number.isFinite(flow) || Math.abs(flow) <= 1e-12) continue;
    const ms = Date.parse(`${dateStr}T00:00:00Z`);
    if (!Number.isFinite(ms)) return null;
    const tau = Math.max(0, Math.round((endMs - ms) / 86_400_000)) / 365.25;
    terms.push([tau, flow]);
  }
  if (terms.length === 0 || terms.every(([tau]) => tau <= 0)) {
    return 0;
  }

  const evalFn = (r: number): readonly [number, number] => {
    const base = 1 + r;
    let f = -endingValue;
    let df = 0;
    for (const [tau, flow] of terms) {
      const pow = base ** tau;
      f += flow * pow;
      if (tau > 0) {
        df += flow * tau * base ** (tau - 1);
      }
    }
    return [f, df];
  };

  const grid = [
    -0.999, -0.95, -0.8, -0.5, -0.25, -0.1, 0.0, 0.05, 0.1, 0.2, 0.35, 0.5, 1.0, 2.0, 5.0, 10.0,
    50.0,
  ];
  let lo = grid[0];
  let hi = grid[1];
  let [prevF] = evalFn(grid[0]);
  if (Math.abs(prevF) <= 1e-9) return grid[0];
  let fLo = prevF;
  let foundBracket = false;

  for (let i = 1; i < grid.length; i++) {
    const r = grid[i];
    const [f] = evalFn(r);
    if (Math.abs(f) <= 1e-9) return r;
    if (Number.isFinite(prevF) && Number.isFinite(f) && Math.sign(prevF) !== Math.sign(f)) {
      lo = grid[i - 1];
      hi = r;
      fLo = prevF;
      foundBracket = true;
      break;
    }
    prevF = f;
  }
  if (!foundBracket) return null;

  let r = 0.5 * (lo + hi);
  const tol = 1e-7 * Math.max(endingValue, 1);
  for (let iter = 0; iter < 80; iter++) {
    const [f, df] = evalFn(r);
    if (!Number.isFinite(f)) {
      r = 0.5 * (lo + hi);
      continue;
    }
    if (Math.abs(f) <= tol || hi - lo <= 1e-10) {
      return r;
    }
    if (Math.sign(f) === Math.sign(fLo)) {
      lo = r;
      fLo = f;
    } else {
      hi = r;
    }
    const newton =
      Number.isFinite(df) && Math.abs(df) > 1e-12
        ? (() => {
            const cand = r - f / df;
            return cand > lo && cand < hi ? cand : null;
          })()
        : null;
    r = newton ?? 0.5 * (lo + hi);
  }
  return r;
}

export function computeMoneyWeightedMetricsFromDcaPoints(
  dates: readonly string[],
  twrValues: readonly number[],
  dcaValues: readonly number[],
  netInvestedValues: readonly (number | undefined)[],
  fallbackRiskFreeRatePct: number,
  dailyRfPcts?: readonly (number | undefined)[],
  dailyDivYields?: readonly (number | undefined)[]
): { metrics: PerformanceMetrics; drawdowns: number[] } | null {
  if (
    dates.length < 2 ||
    twrValues.length !== dates.length ||
    dcaValues.length !== dates.length
  ) {
    return null;
  }
  const startDca = dcaValues[0];
  const endDca = dcaValues[dcaValues.length - 1];
  if (!Number.isFinite(startDca) || startDca <= 0 || !Number.isFinite(endDca)) {
    return null;
  }

  let peakVal = startDca;
  let peakDate = dates[0];
  let maxDd = 0;
  let maxDdPeakDate = dates[0];
  let maxDdTroughDate = dates[0];
  const drawdowns: number[] = [];

  for (let i = 0; i < dcaValues.length; i++) {
    const val = dcaValues[i];
    if (val > peakVal) {
      peakVal = val;
      peakDate = dates[i];
    }
    const dd = peakVal > 1e-12 ? val / peakVal - 1 : 0;
    drawdowns.push(dd);
    if (dd < maxDd) {
      maxDd = dd;
      maxDdPeakDate = peakDate;
      maxDdTroughDate = dates[i];
    }
  }

  const cashflows: Array<readonly [string, number]> = [[dates[0], startDca]];
  let periodNetFlows = 0;
  for (let i = 1; i < dates.length; i++) {
    const prevNet = netInvestedValues[i - 1];
    const currNet = netInvestedValues[i];
    if (
      typeof prevNet === 'number' &&
      typeof currNet === 'number' &&
      Number.isFinite(prevNet) &&
      Number.isFinite(currNet)
    ) {
      const cf = currNet - prevNet;
      if (Math.abs(cf) > 1e-9) {
        cashflows.push([dates[i], cf]);
        periodNetFlows += cf;
      }
    }
  }

  const twrComputed = computeMetricsFromValues(
    dates,
    twrValues,
    fallbackRiskFreeRatePct,
    dailyRfPcts,
    dailyDivYields
  );
  if (!twrComputed) return null;
  const twr = twrComputed.metrics;

  const endDate = dates[dates.length - 1];
  const xirr = computeXirr(cashflows, endDate, endDca) ?? twr.cagr;
  const sharpeRatio =
    twr.annualized_volatility > 1e-12 && Number.isFinite(xirr)
      ? twr.sharpe_ratio + (xirr - twr.cagr) / twr.annualized_volatility
      : twr.sharpe_ratio;

  const periodCapitalBase = startDca + periodNetFlows;
  const totalReturn =
    periodCapitalBase > 1e-6 ? (endDca - periodCapitalBase) / periodCapitalBase : 0;

  return {
    metrics: {
      cagr: xirr,
      annualized_volatility: twr.annualized_volatility,
      dividend_yield: twr.dividend_yield ?? 0,
      max_drawdown: maxDd,
      max_drawdown_peak_date: maxDdPeakDate,
      max_drawdown_trough_date: maxDdTroughDate,
      sharpe_ratio: sharpeRatio,
      total_return: totalReturn,
      final_value: endDca,
      best_day: twr.best_day,
      worst_day: twr.worst_day,
    },
    drawdowns,
  };
}
