import type { AllocationInput, Portfolio, Strategy } from '../types';
import {
  savePortfolioByAllocationKey,
  upsertBacktest,
  upsertPortfolio,
  type Backtest,
} from './portfolioStore';
import { portfolioKey, upsertStrategy } from './strategyStore';

export interface StarterBacktestDef {
  name: string;
  allocations: AllocationInput[];
  nativeStrategies: Strategy[];
  overlayStrategies: Strategy[];
}

const DRIFT_BAND_3_PCT: Strategy = {
  kind: 'drift_band_rebalance',
  name: 'Drift Band ±3%',
  threshold_pct: 3,
};

const RISK_PARITY_63D_WEEKLY: Strategy = {
  kind: 'risk_parity',
  name: 'Risk Parity 63d Weekly',
  vol_lookback_days: 63,
  check_frequency: 'weekly',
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
  max_leverage: 1,
  scale_by_breadth: true,
  check_frequency: 'weekly',
};

const MAX_LEVERAGE_2X_DEFAULT: Strategy = {
  kind: 'leverage',
  name: 'Max Leverage 2x (^IRX + 1.5%)',
  mode: { mode: 'max_leverage', max_leverage: 2 },
  borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
};

const DCA_100_WEEKLY: Strategy = {
  kind: 'dca',
  name: 'DCA +$100 Weekly',
  direction: 'contribute',
  amount: 100,
  frequency: 'weekly',
};

export const DEFAULT_STARTER_STRATEGIES: readonly Strategy[] = [DCA_100_WEEKLY];

export const DEFAULT_STARTER_BACKTESTS: readonly StarterBacktestDef[] = [
  {
    name: 'Slow & Steady',
    allocations: [
      { ticker: 'JAAA', weight: 40 },
      { ticker: 'CLSE', weight: 15 },
      { ticker: 'DBMF', weight: 15 },
      { ticker: 'BTAL', weight: 10 },
      { ticker: 'GLDM', weight: 10 },
      { ticker: 'SPMO', weight: 10 },
    ],
    nativeStrategies: [],
    overlayStrategies: [DRIFT_BAND_3_PCT],
  },
  {
    name: 'Risk Adjusted Growth',
    allocations: [
      { ticker: 'DBMF', weight: 25 },
      { ticker: 'SPMO', weight: 24 },
      { ticker: 'AVUV', weight: 12 },
      { ticker: 'AVDV', weight: 12 },
      { ticker: 'GLDM', weight: 10 },
      { ticker: 'CLSE', weight: 6 },
      { ticker: 'IBIT', weight: 5 },
      { ticker: 'BTAL', weight: 4.2 },
      { ticker: 'TQQQ', weight: 1.8 },
    ],
    nativeStrategies: [],
    overlayStrategies: [DRIFT_BAND_3_PCT],
  },
  {
    name: 'Basic Trend Following',
    allocations: [
      { ticker: 'VT', weight: 60 },
      { ticker: 'USFR', weight: 15 },
      { ticker: 'GLDM', weight: 15 },
      { ticker: 'IBIT', weight: 10 },
    ],
    nativeStrategies: [
      RISK_PARITY_63D_WEEKLY,
      TREND_21_126_WEEKLY,
      VOL_TARGET_15_63_WEEKLY_BREADTH,
      MAX_LEVERAGE_2X_DEFAULT,
    ],
    overlayStrategies: [],
  },
];

/**
 * Ensures the default starter portfolios, strategies, and backtests are populated when the user
 * visits the app without a `?d` (or legacy `?data`/`?series`) URL parameter.
 * Reuses any existing identical portfolios/strategies so user data is never duplicated.
 */
export function prepopulateStarterBacktests(
  existingPortfolios: readonly Portfolio[],
  existingStrategies: readonly Strategy[],
  existingBacktests: readonly Backtest[]
): {
  portfolios: Portfolio[];
  strategies: Strategy[];
  backtests: Backtest[];
} {
  let portfolios = [...existingPortfolios];
  let strategies = [...existingStrategies];
  let backtests = [...existingBacktests];

  for (const starter of DEFAULT_STARTER_BACKTESTS) {
    const nativeStrategies: Strategy[] = [];
    for (const strat of starter.nativeStrategies) {
      const res = upsertStrategy(strategies, strat);
      strategies = res.items;
      nativeStrategies.push(res.saved);
    }

    const overlayStrategies: Strategy[] = [];
    for (const strat of starter.overlayStrategies) {
      const res = upsertStrategy(strategies, strat);
      strategies = res.items;
      overlayStrategies.push(res.saved);
    }

    const slices = starter.allocations.map((a) => ({
      kind: 'ticker' as const,
      symbol: a.ticker,
      weight: a.weight,
    }));
    const candidate: Portfolio = {
      name: starter.name,
      slices,
      ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
    };
    const targetKey = portfolioKey(candidate);
    const identicalExisting = portfolios.find((p) => portfolioKey(p) === targetKey);

    let portfolio: Portfolio;
    if (identicalExisting) {
      portfolio = identicalExisting;
    } else {
      const attempt = savePortfolioByAllocationKey(portfolios, candidate);
      if (attempt.ok) {
        portfolios = attempt.items;
        portfolio = attempt.saved;
      } else {
        let suffix = 2;
        let candidateName = `${starter.name} ${suffix}`;
        while (
          portfolios.some((p) => p.name.trim().toLowerCase() === candidateName.toLowerCase())
        ) {
          suffix += 1;
          candidateName = `${starter.name} ${suffix}`;
        }
        const upserted = upsertPortfolio(portfolios, {
          ...candidate,
          name: candidateName,
        });
        portfolios = upserted.items;
        portfolio = upserted.saved;
      }
    }

    const btRes = upsertBacktest(backtests, {
      portfolio,
      overlay_strategies: overlayStrategies,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    backtests = btRes.items;
  }

  for (const strat of DEFAULT_STARTER_STRATEGIES) {
    strategies = upsertStrategy(strategies, strat).items;
  }

  return { portfolios, strategies, backtests };
}
