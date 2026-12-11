import { Coins, Gauge, RefreshCw, ShieldAlert, TrendingUp } from 'lucide-react';
import type { BenchmarkResult, PerformanceMetrics } from '../types';
import { formatCurrency, formatPct, formatRatio } from '../utils';
import { KpiCard } from './KpiCard';

export interface StrategySummary {
  key: string;
  label: string;
  color: string;
  metrics: PerformanceMetrics;
  rebalanceCount: number | null;
}

interface StrategyKpiStripProps {
  strategy: StrategySummary;
  referenceBenchmark?: BenchmarkResult;
  referenceLabel?: string;
  isMoneyWeighted?: boolean;
}

const DELTA_EPSILON = 1e-6;

function deltaTone(diff: number): 'positive' | 'negative' | 'neutral' {
  if (diff > DELTA_EPSILON) return 'positive';
  if (diff < -DELTA_EPSILON) return 'negative';
  return 'neutral';
}

function formatSignedRatio(diff: number): string {
  if (!Number.isFinite(diff)) return '—';
  const sign = diff > DELTA_EPSILON ? '+' : '';
  return `${sign}${diff.toFixed(2)}`;
}

export function StrategyKpiStrip({
  strategy,
  referenceBenchmark,
  referenceLabel,
  isMoneyWeighted = false,
}: StrategyKpiStripProps) {
  const { metrics } = strategy;
  const benchTag = referenceLabel ?? referenceBenchmark?.ticker ?? '';
  const benchHeaderLabel = referenceBenchmark
    ? referenceBenchmark.label === referenceBenchmark.ticker
      ? referenceBenchmark.ticker
      : `${referenceBenchmark.label} (${referenceBenchmark.ticker})`
    : null;

  const refMetrics = referenceBenchmark?.metrics;
  const cagrDiff = refMetrics ? metrics.cagr - refMetrics.cagr : null;
  const divDiff = refMetrics
    ? (metrics.dividend_yield ?? 0) - (refMetrics.dividend_yield ?? 0)
    : null;
  // Max drawdown values are negative (e.g. -5% vs -18.5%), so a positive diff means a shallower drawdown.
  const ddDiff = refMetrics ? metrics.max_drawdown - refMetrics.max_drawdown : null;
  const sharpeDiff = refMetrics ? metrics.sharpe_ratio - refMetrics.sharpe_ratio : null;

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2 px-1">
        <div className="flex items-center gap-2.5">
          <span
            className="h-2.5 w-2.5 rounded-full"
            style={{ backgroundColor: strategy.color }}
          />
          <h2 className="font-mono text-sm font-semibold tracking-wide text-slate-100">
            {strategy.label}
          </h2>
        </div>
        {benchHeaderLabel ? (
          <span className="rounded-full border border-slate-700/80 bg-slate-950/70 px-2.5 py-0.5 font-mono text-[11px] text-slate-400">
            vs {benchHeaderLabel}
          </span>
        ) : (
          <span className="rounded-full border border-sky-500/30 bg-sky-500/10 px-2.5 py-0.5 font-mono text-[11px] text-sky-300">
            Active Benchmark
          </span>
        )}
      </div>

      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <KpiCard.Root>
          <KpiCard.Header
            label={isMoneyWeighted ? 'CAGR (XIRR)' : 'CAGR'}
            icon={<TrendingUp className="h-4 w-4 text-emerald-400" />}
          />
          <KpiCard.Value tone={metrics.cagr >= 0 ? 'positive' : 'negative'}>
            {formatPct(metrics.cagr, 2, true)}
          </KpiCard.Value>
          <KpiCard.Footer>
            <span>Final: {formatCurrency(metrics.final_value, 0)}</span>
          </KpiCard.Footer>
          {refMetrics && cagrDiff !== null ? (
            <KpiCard.Comparison
              benchmarkLabel={benchTag}
              benchmarkValue={formatPct(refMetrics.cagr, 2, true)}
              delta={formatPct(cagrDiff, 2, true)}
              tone={deltaTone(cagrDiff)}
              title={`${strategy.label} CAGR vs ${benchTag}: ${formatPct(cagrDiff, 2, true)}`}
            />
          ) : (
            <KpiCard.ComparisonPlaceholder />
          )}
        </KpiCard.Root>

        <KpiCard.Root>
          <KpiCard.Header
            label="Dividend Yield"
            icon={<Coins className="h-4 w-4 text-sky-400" />}
          />
          <KpiCard.Value>{formatPct(metrics.dividend_yield ?? 0, 2)}</KpiCard.Value>
          <KpiCard.Footer>
            <span>Avg annual yield</span>
          </KpiCard.Footer>
          {refMetrics && divDiff !== null ? (
            <KpiCard.Comparison
              benchmarkLabel={benchTag}
              benchmarkValue={formatPct(refMetrics.dividend_yield ?? 0, 2)}
              delta={formatPct(divDiff, 2, true)}
              tone={deltaTone(divDiff)}
              title={`${strategy.label} dividend yield vs ${benchTag}: ${formatPct(divDiff, 2, true)}`}
            />
          ) : (
            <KpiCard.ComparisonPlaceholder />
          )}
        </KpiCard.Root>

        <KpiCard.Root>
          <KpiCard.Header
            label="Max Drawdown"
            icon={<ShieldAlert className="h-4 w-4 text-rose-400" />}
          />
          <KpiCard.Value tone="negative">{formatPct(metrics.max_drawdown, 2)}</KpiCard.Value>
          <div className="tabular-nums mt-1 font-mono text-[11px] text-slate-500">
            {metrics.max_drawdown_peak_date} → {metrics.max_drawdown_trough_date}
          </div>
          {refMetrics && ddDiff !== null ? (
            <KpiCard.Comparison
              benchmarkLabel={benchTag}
              benchmarkValue={formatPct(refMetrics.max_drawdown, 2)}
              delta={formatPct(ddDiff, 2, true)}
              tone={deltaTone(ddDiff)}
              title={
                ddDiff >= 0
                  ? `${formatPct(Math.abs(ddDiff), 2)} shallower drawdown than ${benchTag}`
                  : `${formatPct(Math.abs(ddDiff), 2)} deeper drawdown than ${benchTag}`
              }
            />
          ) : (
            <KpiCard.ComparisonPlaceholder />
          )}
        </KpiCard.Root>

        <KpiCard.Root>
          <KpiCard.Header
            label="Sharpe Ratio"
            icon={<Gauge className="h-4 w-4 text-amber-400" />}
          />
          <KpiCard.Value>{formatRatio(metrics.sharpe_ratio)}</KpiCard.Value>
          <KpiCard.Footer>
            {strategy.rebalanceCount !== null ? (
              <span className="inline-flex items-center gap-1">
                <RefreshCw className="h-3 w-3 text-emerald-400" />
                {strategy.rebalanceCount} rebalances
              </span>
            ) : (
              <span>Buy &amp; Hold</span>
            )}
          </KpiCard.Footer>
          {refMetrics && sharpeDiff !== null ? (
            <KpiCard.Comparison
              benchmarkLabel={benchTag}
              benchmarkValue={formatRatio(refMetrics.sharpe_ratio)}
              delta={formatSignedRatio(sharpeDiff)}
              tone={deltaTone(sharpeDiff)}
              title={`${strategy.label} Sharpe ratio vs ${benchTag}: ${formatSignedRatio(sharpeDiff)}`}
            />
          ) : (
            <KpiCard.ComparisonPlaceholder />
          )}
        </KpiCard.Root>
      </div>
    </div>
  );
}
