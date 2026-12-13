import type {
  AllocationInput,
  BenchmarkPoint,
  BenchmarkResult,
  DailyRealizedGains,
  PerformanceMetrics,
  RebalanceEvent,
  RiskFreeRate,
  StrategyMeta,
  StrategyTelemetryPoint,
  TaxDragSummary,
} from './generated';

/** Series row displayed in MetricsTable, EquityChart, and DrawdownChart. */
export type SeriesEntry =
  | ({ kind: 'benchmark' } & BenchmarkResult)
  | {
      kind: 'backtest';
      ticker: string;
      label: string;
      description: string;
      start_date: string;
      end_date: string;
      same_window: boolean;
      expense_ratio_pct: number | null;
      metrics: PerformanceMetrics;
      allocations: AllocationInput[];
      rebalance_count: number;
      rebalance_events: RebalanceEvent[];
      realized_gains?: DailyRealizedGains[];
      tax_drag_summary?: TaxDragSummary;
      strategies?: string[];
      strategy_metadata?: StrategyMeta[];
      strategy_telemetry?: StrategyTelemetryPoint[];
      color: string;
    };

/** Merged multi-series plotting row consumed by EquityChart and DrawdownChart. */
export interface ChartPoint {
  date: string;
  benchmarks: Record<string, number>;
  benchmark_dds: Record<string, number>;
  rebalanced: boolean;
  net_invested?: number;
  benchmarks_dca?: Record<string, number>;
  rf_pct?: number;
  benchmark_divs?: Record<string, number>;
}

/** Synthesized benchmark-only container assembled from single-ticker backtests. */
export interface BenchmarksResponse {
  start_date: string;
  end_date: string;
  initial_capital: number;
  risk_free_rate?: RiskFreeRate;
  risk_free_rate_pct: number;
  benchmarks: BenchmarkResult[];
  series: BenchmarkPoint[];
}

/** Shared structural shape consumed by MetricsTable, EquityChart, and DrawdownChart. */
export interface CommonBacktestView {
  start_date: string;
  end_date: string;
  years: number;
  initial_capital: number;
  risk_free_rate_pct: number;
  /** Rebalance markers for the currently inspected backtest/strategy. */
  activeRebalanceDates?: string[];
  activeRebalanceCount?: number;
  entries: SeriesEntry[];
  series: ChartPoint[];
}
