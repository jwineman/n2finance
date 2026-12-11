import type { Portfolio, Strategy } from '../types';
import {
  backtestKey,
  MAX_SAVED_PORTFOLIOS,
  upsertBacktest,
  type Backtest,
} from './portfolioStore';
import { normalizePortfolio, portfolioKey, upsertStrategy } from './strategyStore';

export interface StarterBacktestDef {
  portfolio: Portfolio;
  overlayStrategies: Strategy[];
  /** Selects this starter backtest by default when no `?d` URL parameter is present. */
  defaultSelected?: boolean;
}

const DRIFT_BAND_3_PCT: Strategy = {
  kind: 'drift_band_rebalance',
  name: 'Drift Band ±3%',
  threshold_pct: 3,
};

const TREND_21_126_WEEKLY: Strategy = {
  kind: 'trend_following',
  name: 'Trend 21/126d Weekly',
  fast_lookback_days: 21,
  slow_lookback_days: 126,
  check_frequency: 'weekly',
  cash_ticker: null,
};

const VOL_TARGET_15_63_WEEKLY_BREADTH: Strategy = {
  kind: 'volatility_targeting',
  name: 'Vol Target 15% 63d Weekly Breadth',
  target_vol_pct: 15,
  vol_lookback_days: 63,
  target_mode: 'breadth_scaled',
  check_frequency: 'weekly',
};

const RISK_PARITY_63D_WEEKLY: Strategy = {
  kind: 'risk_parity',
  name: 'Risk Parity 63d Weekly',
  vol_lookback_days: 63,
  check_frequency: 'weekly',
};

const DCA_100_WEEKLY: Strategy = {
  kind: 'dca',
  name: 'DCA +$100 Weekly',
  direction: 'contribute',
  amount: 100,
  frequency: 'weekly',
};

export const DEFAULT_STARTER_STRATEGIES: readonly Strategy[] = [DCA_100_WEEKLY];

const SLOW_AND_STEADY_PORTFOLIO: Portfolio = {
  name: 'Slow & Steady',
  slices: [
    { kind: 'ticker', symbol: 'JAAA', weight: 40 },
    { kind: 'ticker', symbol: 'CLSE', weight: 15 },
    { kind: 'ticker', symbol: 'DBMF', weight: 15 },
    { kind: 'ticker', symbol: 'BTAL', weight: 10 },
    { kind: 'ticker', symbol: 'GLDM', weight: 10 },
    { kind: 'ticker', symbol: 'SPMO', weight: 10 },
  ],
};

const RISK_ADJUSTED_GROWTH_PORTFOLIO: Portfolio = {
  name: 'Risk Adjusted Growth',
  slices: [
    { kind: 'ticker', symbol: 'DBMF', weight: 25 },
    { kind: 'ticker', symbol: 'SPMO', weight: 24 },
    { kind: 'ticker', symbol: 'AVUV', weight: 12 },
    { kind: 'ticker', symbol: 'AVDV', weight: 12 },
    { kind: 'ticker', symbol: 'GLDM', weight: 10 },
    { kind: 'ticker', symbol: 'CLSE', weight: 6 },
    { kind: 'ticker', symbol: 'IBIT', weight: 5 },
    { kind: 'ticker', symbol: 'BTAL', weight: 4.2 },
    { kind: 'ticker', symbol: 'TQQQ', weight: 1.8 },
  ],
};

const BLENDED_BASIC_TREND_SLICE: Portfolio = {
  name: 'Basic Trend Following',
  slices: [
    { kind: 'ticker', symbol: 'VT', weight: 60 },
    { kind: 'ticker', symbol: 'GLDM', weight: 30 },
    { kind: 'ticker', symbol: 'IBIT', weight: 10 },
  ],
  strategies: [TREND_21_126_WEEKLY, RISK_PARITY_63D_WEEKLY],
};

const BLENDED_80_20_PORTFOLIO: Portfolio = {
  name: 'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
  slices: [
    { kind: 'portfolio', portfolio: RISK_ADJUSTED_GROWTH_PORTFOLIO, weight: 80 },
    { kind: 'portfolio', portfolio: BLENDED_BASIC_TREND_SLICE, weight: 20 },
  ],
  strategies: [DRIFT_BAND_3_PCT],
};

const BASIC_TREND_FOLLOWING_PORTFOLIO: Portfolio = {
  name: 'Basic Trend Following',
  slices: [
    { kind: 'ticker', symbol: 'VT', weight: 60 },
    { kind: 'ticker', symbol: 'GLDM', weight: 30 },
    { kind: 'ticker', symbol: 'IBIT', weight: 10 },
  ],
  strategies: [TREND_21_126_WEEKLY, VOL_TARGET_15_63_WEEKLY_BREADTH, RISK_PARITY_63D_WEEKLY],
};

export const DEFAULT_STARTER_BACKTESTS: readonly StarterBacktestDef[] = [
  {
    portfolio: SLOW_AND_STEADY_PORTFOLIO,
    overlayStrategies: [DRIFT_BAND_3_PCT],
  },
  {
    portfolio: RISK_ADJUSTED_GROWTH_PORTFOLIO,
    overlayStrategies: [DRIFT_BAND_3_PCT],
  },
  {
    portfolio: BLENDED_80_20_PORTFOLIO,
    overlayStrategies: [],
  },
  {
    portfolio: BASIC_TREND_FOLLOWING_PORTFOLIO,
    overlayStrategies: [],
    defaultSelected: true,
  },
];

function collectPortfolioStrategies(portfolio: Portfolio): Strategy[] {
  const own = portfolio.strategies ?? [];
  const nested = portfolio.slices.flatMap((slice) =>
    slice.kind === 'portfolio' ? collectPortfolioStrategies(slice.portfolio) : []
  );
  return [...own, ...nested];
}

function normalizeName(name: string): string {
  return name.trim().toLowerCase();
}

/**
 * Ensures the default starter portfolios, strategies, and backtests are populated when the user
 * visits the app without a `?d` (or legacy `?data`/`?series`) URL parameter.
 *
 * When a user's localStorage contains a conflicting portfolio (matching a starter's name or
 * structural content key), the canonical starter definition takes precedence while unrelated
 * user portfolios are preserved up to `MAX_SAVED_PORTFOLIOS`.
 */
export function prepopulateStarterBacktests(
  existingPortfolios: readonly Portfolio[],
  existingStrategies: readonly Strategy[],
  existingBacktests: readonly Backtest[]
): {
  portfolios: Portfolio[];
  strategies: Strategy[];
  backtests: Backtest[];
  selectedBacktestKey: string | null;
} {
  let strategies = [...existingStrategies];
  let backtests = [...existingBacktests];
  let selectedBacktestKey: string | null = null;
  const starterPortfolios: Portfolio[] = [];

  for (const starter of DEFAULT_STARTER_BACKTESTS) {
    for (const strat of collectPortfolioStrategies(starter.portfolio)) {
      strategies = upsertStrategy(strategies, strat).items;
    }

    const overlayStrategies: Strategy[] = [];
    for (const strat of starter.overlayStrategies) {
      const res = upsertStrategy(strategies, strat);
      strategies = res.items;
      overlayStrategies.push(res.saved);
    }

    const canonical = normalizePortfolio(starter.portfolio);
    starterPortfolios.push(canonical);

    const btRes = upsertBacktest(backtests, {
      portfolio: canonical,
      overlay_strategies: overlayStrategies,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    backtests = btRes.items;
    if (starter.defaultSelected) {
      selectedBacktestKey = backtestKey(btRes.backtest);
    }
  }

  for (const strat of DEFAULT_STARTER_STRATEGIES) {
    strategies = upsertStrategy(strategies, strat).items;
  }

  const starterNames = new Set(starterPortfolios.map((p) => normalizeName(p.name)));
  const starterKeys = new Set(starterPortfolios.map((p) => portfolioKey(p)));
  const nonConflictingUserPortfolios = existingPortfolios
    .map((p) => normalizePortfolio(p))
    .filter((p) => !starterNames.has(normalizeName(p.name)) && !starterKeys.has(portfolioKey(p)));

  const portfolios = [...starterPortfolios, ...nonConflictingUserPortfolios].slice(
    0,
    MAX_SAVED_PORTFOLIOS
  );

  return { portfolios, strategies, backtests, selectedBacktestKey };
}
