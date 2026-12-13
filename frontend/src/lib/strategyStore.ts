/**
 * Cycle-free public barrel for strategy, portfolio-tree, and backtest-spec domain operations.
 * All implementations live in the strict DAG under `./domain/*` and `./storage/*`.
 */
export type { Portfolio, PortfolioSlice, Strategy } from '../types';
export {
  DEFAULT_BORROW_SPREAD_PCT,
  MAX_SAVED_STRATEGIES,
  MAX_VOL_LOOKBACK_DAYS,
  MIN_VOL_LOOKBACK_DAYS,
  STRATEGIES_STORAGE_KEY,
  dedupeStrategies,
  dedupeStrategyValues,
  formatBorrowRate,
  formatShortStrategyTag,
  formatStrategyName,
  formatStrategySummary,
  isValidStrategy,
  normalizeStrategy,
  removeStrategy,
  strategyKey,
  strategyPhaseRank,
  upsertStrategy,
  type DedupeStrategiesResult,
} from './domain/strategy';
export {
  collectNestedBuiltInStrategies,
  computeEffectiveLeafAllocations,
  computePortfolioLeafAllocations,
  formatPortfolioDisplayName,
  importOrDedupePortfolio,
  importSharedPortfolioSpec,
  isInlineTickerPortfolio,
  normalizePortfolio,
  portfolioContainsKey,
  portfolioKey,
  portfolioSignature,
  portfolioUsesStrategy,
  portfoliosUsingPortfolio,
  portfoliosUsingStrategy,
  replacePortfolioInTree,
  type NestedBuiltInStrategy,
} from './domain/portfolio';
export {
  compileBacktestToPortfolioSpec,
  computeBacktestSpecKey,
  formatBacktestDisplayName,
  formatBacktestLabel,
} from './domain/backtest';
export {
  loadStrategies,
  loadStrategiesWithMigration,
  persistStrategies,
  type LoadStrategiesResult,
} from './storage/persistence';
