export interface AllocationInput {
  ticker: string;
  weight: number;
}

export type TradeSide = 'buy' | 'sell';

export interface Trade {
  ticker: string;
  side: TradeSide;
  shares: number;
  dollar_amount: number;
  price: number;
}

export type CashFlowDirection = 'contribute' | 'withdraw';
export type DcaFrequency = 'weekly' | 'biweekly' | 'monthly' | 'quarterly';
export type RebalanceCadence = 'daily' | 'monthly' | 'quarterly' | 'yearly';
export type DividendPolicy = 'water_fill' | 'drip';
export type VolTargetMode = 'fixed' | 'breadth_scaled';
export type LeverageCheckFreq = 'daily' | 'weekly' | 'monthly' | 'quarterly';

export type BorrowRate =
  | { kind: 'risk_free_plus_spread'; spread_pct: number }
  | { kind: 'fixed'; rate_pct: number };

export type LeverageMode =
  | { mode: 'fixed_ratio'; target_leverage: number; check_frequency: LeverageCheckFreq }
  | { mode: 'fixed_debt'; debt_amount: number; check_frequency: LeverageCheckFreq }
  | { mode: 'max_leverage'; max_leverage: number };

export type RebalanceSchedule =
  | { mode: 'calendar'; cadence: RebalanceCadence }
  | { mode: 'interval'; start_date: string; interval_days: number };

export type Strategy =
  | {
      kind: 'trend_following';
      name: string;
      fast_lookback_days: number;
      slow_lookback_days: number;
      check_frequency: TrendRebalanceFreq;
      cash_ticker?: string | null;
    }
  | {
      kind: 'dca';
      name: string;
      direction: CashFlowDirection;
      amount: number;
      frequency: DcaFrequency;
    }
  | {
      kind: 'drift_band_rebalance';
      name: string;
      threshold_pct: number;
    }
  | {
      kind: 'time_based_rebalance';
      name: string;
      schedule: RebalanceSchedule;
    }
  | {
      kind: 'risk_parity';
      name: string;
      vol_lookback_days: number;
      check_frequency: TrendRebalanceFreq;
    }
  | {
      kind: 'volatility_targeting';
      name: string;
      target_vol_pct: number;
      vol_lookback_days: number;
      target_mode: VolTargetMode;
      check_frequency: TrendRebalanceFreq;
    }
  | {
      kind: 'leverage';
      name: string;
      mode: LeverageMode;
      borrow_rate: BorrowRate;
    }
  | {
      kind: 'dividend_reinvestment';
      name: string;
      policy: DividendPolicy;
    }
  | {
      kind: 'tax_drag';
      name: string;
      lot_method: LotMethod;
      short_term_rate_pct: number;
      long_term_rate_pct: number;
      dividend_rate_pct: number;
    };

export type PortfolioSlice =
  | { kind: 'ticker'; symbol: string; weight: number }
  | { kind: 'portfolio'; portfolio: Portfolio; weight: number };

export interface Portfolio {
  name: string;
  slices: PortfolioSlice[];
  strategies?: Strategy[];
}

export interface DcaSummary {
  total_contributed: number;
  total_withdrawn: number;
  net_invested: number;
  ending_value: number;
  dollar_gain: number;
  benchmark_ending_values: Record<string, number>;
  money_weighted_metrics?: PerformanceMetrics;
}

export type RiskFreeRate =
  | { kind: 'historical' }
  | { kind: 'fixed'; rate_pct: number };

export interface BacktestRequest {
  portfolio: Portfolio;
  initial_capital: number;
  risk_free_rate: RiskFreeRate;
  align_to_benchmarks: boolean;
  include_benchmarks?: boolean;
  start_date: string | null;
  end_date: string | null;
}

export interface PerformanceMetrics {
  cagr: number;
  annualized_volatility: number;
  dividend_yield?: number;
  max_drawdown: number;
  max_drawdown_peak_date: string;
  max_drawdown_trough_date: string;
  sharpe_ratio: number;
  total_return: number;
  final_value: number;
  best_day: number;
  worst_day: number;
}

export type RebalanceTrigger =
  | { kind: 'drift_band'; ticker: string; drift_pct: number }
  | { kind: 'calendar'; strategy: string; drift_pct: number }
  | { kind: 'signal'; strategy: string };

export type LotMethod = 'fifo' | 'hifo';

export interface RealizedGain {
  short_term: number;
  long_term: number;
}

export interface TaxLotRealization {
  fifo: RealizedGain;
  hifo: RealizedGain;
}

export interface DailyRealizedGains {
  date: string;
  fifo: RealizedGain;
  hifo: RealizedGain;
}

export interface TaxDragSummary {
  total_tax_paid: number;
  short_term_tax_paid: number;
  long_term_tax_paid: number;
  dividend_tax_paid: number;
  tax_payments: number;
  remaining_st_loss_carryforward: number;
  remaining_lt_loss_carryforward: number;
}

export type DataOrigin = 'cache' | 'upstream';

export interface StrategyTelemetryPoint {
  date: string;
  gross_exposure_pct: number;
  trend_exposure: number;
  ticker_trend_exposure?: Record<string, number>;
  weights?: Record<string, number>;
}

export interface RebalanceEvent {
  date: string;
  portfolio_value: number;
  triggers: RebalanceTrigger[];
  weights_before: Record<string, number>;
  weights_after: Record<string, number>;
  trades?: Trade[];
  realized_gains?: TaxLotRealization;
}

export interface TickerCoverage {
  ticker: string;
  proxy_ticker: string | null;
  name: string | null;
  first_date: string;
  last_date: string;
  total_rows: number;
  origin: DataOrigin;
}

export interface BenchmarkResult {
  ticker: string;
  label: string;
  description: string;
  start_date: string;
  end_date: string;
  same_window: boolean;
  expense_ratio_pct: number | null;
  metrics: PerformanceMetrics;
  allocations?: AllocationInput[];
}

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
      strategy_telemetry?: StrategyTelemetryPoint[];
      color: string;
    };

export interface PortfolioResult {
  label: string;
  allocations: AllocationInput[];
  rebalance_count: number;
  rebalance_events: RebalanceEvent[];
  realized_gains?: DailyRealizedGains[];
  tax_drag_summary?: TaxDragSummary;
  expense_ratio_pct: number | null;
  metrics: PerformanceMetrics;
  strategies?: string[];
  strategy_telemetry?: StrategyTelemetryPoint[];
}

/** One daily portfolio observation emitted by `POST /api/backtest`. */
export interface BacktestPoint {
  date: string;
  value: number;
  dd: number;
  rebalanced?: boolean;
  rf_pct?: number;
  div_yield?: number;
  dca_value?: number;
  dca_dd?: number;
  net_invested?: number;
}

/** One daily benchmark observation synthesized from single-ticker backtest responses. */
export interface BenchmarkPoint {
  date: string;
  benchmarks: Record<string, number>;
  benchmark_dds: Record<string, number>;
  benchmarks_dca?: Record<string, number>;
  rf_pct?: number;
  benchmark_divs?: Record<string, number>;
}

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

export interface BacktestResponse {
  start_date: string;
  end_date: string;
  trading_days: number;
  years: number;
  initial_capital: number;
  risk_free_rate?: RiskFreeRate;
  risk_free_rate_pct: number;
  limiting_ticker: string;
  ticker_coverage: TickerCoverage[];
  portfolio: PortfolioResult;
  benchmarks: BenchmarkResult[];
  series: BacktestPoint[];
  benchmark_series?: BenchmarkPoint[];
  dca_summary?: DcaSummary;
}

export interface BenchmarksResponse {
  start_date: string;
  end_date: string;
  initial_capital: number;
  risk_free_rate?: RiskFreeRate;
  risk_free_rate_pct: number;
  benchmarks: BenchmarkResult[];
  series: BenchmarkPoint[];
}

export type TrendRebalanceFreq = 'daily' | 'weekly' | 'monthly';

/** Shared structural shape consumed by MetricsTable, EquityChart, and DrawdownChart */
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

export type SearchAssetKind =
  | 'etf'
  | 'equity'
  | 'mutual_fund'
  | 'index'
  | 'crypto'
  | 'on_chain';

export interface TickerSearchResult {
  symbol: string;
  display: string;
  name: string;
  asset_kind: SearchAssetKind;
  exchange: string;
  liquidity_usd?: number;
}

export interface TickerSearchResponse {
  query: string;
  results: TickerSearchResult[];
}
