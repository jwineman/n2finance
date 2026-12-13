// AUTO-GENERATED from Rust wire models via `ts-rs` — DO NOT EDIT MANUALLY.
// Regenerate with: UPDATE_TS_TYPES=1 cargo test -p backtester-web ts_bindings

export type AllocationInput = { ticker: string, weight: number, };

export type TradeSide = "buy" | "sell";

export type Trade = { ticker: string, side: TradeSide, shares: number, dollar_amount: number, price: number, };

export type CashFlowDirection = "contribute" | "withdraw";

export type DcaFrequency = "weekly" | "biweekly" | "monthly" | "quarterly";

export type RebalanceCadence = "daily" | "monthly" | "quarterly" | "yearly";

export type RebalanceSchedule = { "mode": "calendar", cadence: RebalanceCadence, } | { "mode": "interval", start_date: string, interval_days: number, };

export type DividendPolicy = "water_fill" | "drip";

export type VolTargetMode = "breadth_scaled" | "fixed";

export type LeverageCheckFreq = "daily" | "weekly" | "monthly" | "quarterly";

export type BorrowRate = { "kind": "risk_free_plus_spread", spread_pct: number, } | { "kind": "fixed", rate_pct: number, };

export type LeverageMode = { "mode": "fixed_ratio", target_leverage: number, check_frequency: LeverageCheckFreq, } | { "mode": "fixed_debt", debt_amount: number, check_frequency: LeverageCheckFreq, } | { "mode": "max_leverage", max_leverage: number, };

export type TrendRebalanceFreq = "daily" | "weekly" | "monthly";

export type LotMethod = "fifo" | "hifo";

export type StrategyKind = "trend_following" | "dca" | "drift_band_rebalance" | "time_based_rebalance" | "risk_parity" | "volatility_targeting" | "leverage" | "dividend_reinvestment" | "tax_drag";

export type Strategy = { "kind": "trend_following", name: string, fast_lookback_days: number, slow_lookback_days: number, check_frequency: TrendRebalanceFreq, cash_ticker?: string | null, } | { "kind": "dca", name: string, direction: CashFlowDirection, amount: number, frequency: DcaFrequency, } | { "kind": "drift_band_rebalance", name: string, threshold_pct: number, } | { "kind": "time_based_rebalance", name: string, schedule: RebalanceSchedule, } | { "kind": "risk_parity", name: string, vol_lookback_days: number, check_frequency: TrendRebalanceFreq, } | { "kind": "volatility_targeting", name: string, target_vol_pct: number, vol_lookback_days: number, target_mode: VolTargetMode, check_frequency: TrendRebalanceFreq, } | { "kind": "leverage", name: string, mode: LeverageMode, borrow_rate: BorrowRate, } | { "kind": "dividend_reinvestment", name: string, policy: DividendPolicy, } | { "kind": "tax_drag", name: string, lot_method: LotMethod, short_term_rate_pct: number, long_term_rate_pct: number, dividend_rate_pct: number, };

export type StrategyMeta = { name: string, kind: StrategyKind, };

export type AllocationTarget = { "kind": "ticker", symbol: string, } | { "kind": "portfolio", portfolio: Portfolio, };

export type PortfolioSlice = { weight: number, } & ({ "kind": "ticker", symbol: string, } | { "kind": "portfolio", portfolio: Portfolio, });

export type Portfolio = { name: string, slices: Array<PortfolioSlice>, strategies?: Array<Strategy>, };

export type RiskFreeRate = { "kind": "historical" } | { "kind": "fixed", rate_pct: number, };

export type SpliceBoundary = { "kind": "live_inception" } | { "kind": "before_date", date: string, };

export type InceptionMode = "common_start" | "available_slices";

export type BackfillSource = { "kind": "ticker", symbol: string, } | { "kind": "stored_index", symbol: string, } | { "kind": "portfolio", portfolio: Portfolio, inception_mode?: InceptionMode, };

export type PriceFeedRule = { "kind": "direct" } | { "kind": "proxy", source_symbol: string, label?: string, } | { "kind": "stitch", source: BackfillSource, label: string, fee_drag_bps: number, boundary: SpliceBoundary, };

export type BacktestRequest = { portfolio: Portfolio, initial_capital: number, risk_free_rate: RiskFreeRate, align_to_benchmarks: boolean, include_benchmarks?: boolean, start_date: string | null, end_date: string | null, price_feeds?: { [key in string]?: PriceFeedRule }, };

export type PerformanceMetrics = { cagr: number, annualized_volatility: number, dividend_yield?: number, max_drawdown: number, max_drawdown_peak_date: string, max_drawdown_trough_date: string, sharpe_ratio: number, total_return: number, final_value: number, best_day: number, worst_day: number, };

export type RebalanceTrigger = { "kind": "drift_band", ticker: string, drift_pct: number, } | { "kind": "calendar", strategy: string, drift_pct: number, } | { "kind": "signal", strategy: string, };

export type RealizedGain = { short_term: number, long_term: number, };

export type TaxLotRealization = { fifo: RealizedGain, hifo: RealizedGain, };

export type DailyRealizedGains = { date: string, fifo: RealizedGain, hifo: RealizedGain, };

export type TaxDragSummary = { total_tax_paid: number, short_term_tax_paid: number, long_term_tax_paid: number, dividend_tax_paid: number, tax_payments: number, remaining_st_loss_carryforward: number, remaining_lt_loss_carryforward: number, };

export type DataOrigin = "cache" | "upstream";

export type StrategyTelemetryPoint = { date: string, 
/**
 * Total invested market value as a percentage of portfolio equity (e.g., `100.0` = 1x, `150.0` = 1.5x margin, `0.0` = all cash).
 */
gross_exposure_pct: number, 
/**
 * Weighted portfolio-wide trend exposure scale (`0.0` = cash, `0.5` = half, `1.0` = full).
 */
trend_exposure: number, 
/**
 * Per-ticker trend exposure scale (`0.0`, `0.5`, or `1.0`) for exact per-asset MA crossover shading.
 */
ticker_trend_exposure?: { [key in string]?: number }, 
/**
 * Rolled-up percentage weights per leaf ticker (plus `"CASH"` when non-negligible), rounded to 1 decimal place.
 */
weights?: { [key in string]?: number }, };

export type RebalanceEvent = { date: string, portfolio_value: number, triggers?: Array<RebalanceTrigger>, weights_before: { [key in string]?: number }, weights_after: { [key in string]?: number }, trades?: Array<Trade>, realized_gains?: TaxLotRealization, };

export type TickerCoverage = { ticker: string, proxy_ticker: string | null, name: string | null, first_date: string, last_date: string, total_rows: number, origin: DataOrigin, };

export type BenchmarkResult = { ticker: string, label: string, description: string, start_date: string, end_date: string, same_window: boolean, expense_ratio_pct: number | null, metrics: PerformanceMetrics, allocations?: Array<AllocationInput>, };

export type PortfolioResult = { label: string, allocations: Array<AllocationInput>, rebalance_count: number, rebalance_events: Array<RebalanceEvent>, realized_gains?: Array<DailyRealizedGains>, tax_drag_summary?: TaxDragSummary, expense_ratio_pct: number | null, metrics: PerformanceMetrics, strategies?: Array<string>, strategy_metadata?: Array<StrategyMeta>, strategy_telemetry?: Array<StrategyTelemetryPoint>, };

export type DcaSummary = { total_contributed: number, total_withdrawn: number, net_invested: number, ending_value: number, dollar_gain: number, benchmark_ending_values: { [key in string]?: number }, money_weighted_metrics?: PerformanceMetrics, };

export type BacktestPoint = { date: string, value: number, dd: number, rebalanced?: boolean, rf_pct?: number, div_yield?: number, dca_value?: number, dca_dd?: number, net_invested?: number, };

export type BenchmarkPoint = { date: string, benchmarks?: { [key in string]?: number }, benchmark_dds?: { [key in string]?: number }, benchmarks_dca?: { [key in string]?: number }, rf_pct?: number, benchmark_divs?: { [key in string]?: number }, };

export type BacktestResponse = { start_date: string, end_date: string, trading_days: number, years: number, initial_capital: number, risk_free_rate: RiskFreeRate, risk_free_rate_pct: number, limiting_ticker: string, ticker_coverage: Array<TickerCoverage>, portfolio: PortfolioResult, benchmarks: Array<BenchmarkResult>, series: Array<BacktestPoint>, benchmark_series?: Array<BenchmarkPoint>, dca_summary?: DcaSummary, };

export type SearchAssetKind = "etf" | "equity" | "mutual_fund" | "index" | "crypto" | "on_chain";

export type TickerSearchResult = { 
/**
 * Canonical value written into the portfolio/benchmark field (`VTI`, `HYPE32196-USD`, `base:0x...`).
 */
symbol: string, 
/**
 * Short ticker display label (`VTI`, `HYPE32196-USD`, `DRV`).
 */
display: string, 
/**
 * Human-readable asset name (`Vanguard Total Stock Market ETF`, `Hyperliquid USD`, `DRV / USDC`).
 */
name: string, asset_kind: SearchAssetKind, 
/**
 * Exchange or blockchain network badge (`NYSEArca`, `CCC`, `Base`, `Solana`, `Robinhood`).
 */
exchange: string, liquidity_usd?: number, };

export type TickerSearchResponse = { query: string, results: Array<TickerSearchResult>, };

