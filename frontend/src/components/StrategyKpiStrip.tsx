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
  referenceLabel: string;
  isMoneyWeighted?: boolean;
}

export function StrategyKpiStrip({
  strategy,
  referenceBenchmark,
  referenceLabel,
  isMoneyWeighted = false,
}: StrategyKpiStripProps) {
  const { metrics } = strategy;

  return (
    <div className="space-y-3">
      <div className="flex items-center gap-2.5 px-1">
        <span
          className="h-2.5 w-2.5 rounded-full"
          style={{ backgroundColor: strategy.color }}
        />
        <h2 className="font-mono text-sm font-semibold tracking-wide text-slate-100">
          {strategy.label}
        </h2>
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
            {referenceBenchmark && (
              <span className="tabular-nums font-mono text-slate-500">
                {referenceLabel} {formatPct(referenceBenchmark.metrics.cagr, 2, true)}
              </span>
            )}
          </KpiCard.Footer>
        </KpiCard.Root>

        <KpiCard.Root>
          <KpiCard.Header
            label="Dividend Yield"
            icon={<Coins className="h-4 w-4 text-sky-400" />}
          />
          <KpiCard.Value>{formatPct(metrics.dividend_yield ?? 0, 2)}</KpiCard.Value>
          <KpiCard.Footer>
            <span>Avg annual yield</span>
            {referenceBenchmark && (
              <span className="tabular-nums font-mono text-slate-500">
                {referenceLabel} {formatPct(referenceBenchmark.metrics.dividend_yield ?? 0, 2)}
              </span>
            )}
          </KpiCard.Footer>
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
              <span />
            )}
            {referenceBenchmark && (
              <span className="tabular-nums font-mono text-slate-500">
                {referenceLabel} {formatRatio(referenceBenchmark.metrics.sharpe_ratio)}
              </span>
            )}
          </KpiCard.Footer>
        </KpiCard.Root>
      </div>
    </div>
  );
}
