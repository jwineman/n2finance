/**
 * Cycle-free public barrel for portfolio CRUD, backtest identity, persistence, and chart-view
 * merging. All implementations live in the strict DAG under `./domain/*`, `./storage/*`, and
 * `./view/*`.
 */
export type { BacktestPoint, Portfolio, PortfolioSlice } from '../types';
export {
  MAX_SAVED_PORTFOLIOS,
  PORTFOLIOS_STORAGE_KEY,
  dedupePortfolios,
  isValidPortfolio,
  removePortfolio,
  savePortfolioByAllocationKey,
  upsertPortfolio,
  type DedupePortfoliosResult,
  type SavePortfolioResult,
} from './domain/portfolio';
export {
  DEFAULT_BACKTEST_BENCHMARK,
  MAX_SAVED_BACKTESTS,
  backtestIdentityKey,
  backtestKey,
  collectUniqueBenchmarkTickers,
  removeBacktest,
  removeBacktestsForPortfolio,
  resolveBacktestBenchmarkTicker,
  upsertBacktest,
  type Backtest,
  type BacktestSnapshot,
  type ChartDateRange,
  type MergeViewOptions,
} from './domain/backtest';
export {
  loadPortfolios,
  loadPortfoliosWithMigration,
  persistPortfolios,
} from './storage/persistence';
export {
  buildBaseViewFromBenchmarks,
  buildBenchmarksResponseFromSingleBacktest,
  buildEmptyBaseView,
  combineBenchmarksResponses,
  mergeBacktestsIntoView,
  snapshotFromResponse,
} from './view/mergeBacktestView';
