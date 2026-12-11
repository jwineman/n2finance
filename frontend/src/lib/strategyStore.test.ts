import { describe, expect, it } from 'vitest';
import { createMemoryStorage } from '../test/fixtures';
import type { Portfolio } from './portfolioStore';
import {
  compileBacktestToPortfolioSpec,
  computeBacktestSpecKey,
  computePortfolioLeafAllocations,
  dedupeStrategies,
  formatBacktestLabel,
  formatPortfolioDisplayName,
  formatShortStrategyTag,
  formatStrategyName,
  formatStrategySummary,
  importSharedPortfolioSpec,
  isValidStrategy,
  loadStrategies,
  loadStrategiesWithMigration,
  persistStrategies,
  portfolioContainsKey,
  portfolioKey,
  portfoliosUsingPortfolio,
  portfoliosUsingStrategy,
  portfolioUsesStrategy,
  removeStrategy,
  replacePortfolioInTree,
  STRATEGIES_STORAGE_KEY,
  strategyKey,
  upsertStrategy,
  type Strategy,
} from './strategyStore';

describe('strategyStore', () => {
  it('persists, updates, and deletes Trend Following and DCA strategies in localStorage', () => {
    const store = createMemoryStorage();
    const { items: afterFirst, saved: trend } = upsertStrategy([], {
      kind: 'trend_following',
      name: 'Dual Trend 21/126',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly',
      cash_ticker: 'USFR',
    });
    const { items: afterSecond, saved: dca } = upsertStrategy(afterFirst, {
      kind: 'dca',
      name: 'Monthly +$500',
      direction: 'contribute',
      amount: 500,
      frequency: 'monthly',
    });

    persistStrategies(afterSecond, store);
    expect(store.getItem(STRATEGIES_STORAGE_KEY)).not.toBeNull();

    const loaded = loadStrategies(store);
    expect(loaded).toHaveLength(2);
    expect(loaded[0].name).toBe('Trend 21/126d Weekly → USFR');
    expect(loaded[1].name).toBe('DCA +$500 Monthly');

    // Re-saving the exact same strategy parameters deduplicates cleanly without creating a duplicate
    const { items: deduped } = upsertStrategy(loaded, {
      kind: 'dca',
      name: 'anything',
      direction: 'contribute',
      amount: 500,
      frequency: 'monthly',
    });
    expect(deduped).toHaveLength(2);

    const remaining = removeStrategy(deduped, strategyKey(trend));
    expect(remaining).toHaveLength(1);
    expect(remaining[0]).toEqual(dca);
  });

  it('detects which portfolios reference a strategy or sub-portfolio recursively', () => {
    const { saved: trend } = upsertStrategy([], {
      kind: 'trend_following',
      name: '',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly',
      cash_ticker: null,
    });
    const { saved: drift } = upsertStrategy([], {
      kind: 'drift_band_rebalance',
      name: '',
      threshold_pct: 3,
    });
    const child: Portfolio = {
      name: 'Child Sleeve',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      strategies: [trend],
    };
    const parent: Portfolio = {
      name: 'Parent Blend',
      slices: [
        { kind: 'portfolio', portfolio: child, weight: 60 },
        { kind: 'ticker', symbol: 'BND', weight: 40 },
      ],
    };
    const standalone: Portfolio = {
      name: 'Standalone',
      slices: [{ kind: 'ticker', symbol: 'VTI', weight: 100 }],
    };

    expect(portfolioUsesStrategy(child, strategyKey(trend))).toBe(true);
    expect(portfolioUsesStrategy(parent, strategyKey(trend))).toBe(true);
    expect(portfolioUsesStrategy(standalone, strategyKey(trend))).toBe(false);
    expect(
      portfoliosUsingStrategy([child, parent, standalone], strategyKey(trend)).map((p) => p.name)
    ).toEqual(['Child Sleeve', 'Parent Blend']);
    expect(portfoliosUsingStrategy([child, parent, standalone], strategyKey(drift))).toEqual([]);

    expect(
      portfoliosUsingPortfolio([child, parent, standalone], portfolioKey(child)).map((p) => p.name)
    ).toEqual(['Parent Blend']);
    expect(portfoliosUsingPortfolio([child, parent, standalone], portfolioKey(parent))).toEqual([]);
  });

  it('compiles recursive nested portfolios and per-node strategies directly without a separate PortfolioSpec type', () => {
    const { saved: trendStrat } = upsertStrategy([], {
      kind: 'trend_following',
      name: 'Trend 21/126',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'daily',
      cash_ticker: null,
    });
    const { saved: dcaStrat } = upsertStrategy([], {
      kind: 'dca',
      name: 'Monthly +$1k',
      direction: 'contribute',
      amount: 1000,
      frequency: 'monthly',
    });
    const { saved: drift3 } = upsertStrategy([], {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    });
    const { saved: drift5 } = upsertStrategy([], {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±5%',
      threshold_pct: 5,
    });

    const portB: Portfolio = {
      name: 'Portfolio B',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      strategies: [drift3],
    };
    const portC: Portfolio = {
      name: 'Portfolio C',
      slices: [
        { kind: 'ticker', symbol: 'GLDM', weight: 50 },
        { kind: 'ticker', symbol: 'DBMF', weight: 50 },
      ],
      strategies: [trendStrat, drift5],
    };
    const portA: Portfolio = {
      name: 'Portfolio A',
      slices: [
        { kind: 'portfolio', portfolio: portB, weight: 50 },
        { kind: 'portfolio', portfolio: portC, weight: 50 },
      ],
    };

    const compiled = compileBacktestToPortfolioSpec({
      portfolio: portA,
      overlay_strategies: [dcaStrat, drift3],
    });

    expect(compiled.name).toBe('Portfolio A');
    expect(compiled.strategies?.map((s) => s.kind)).toEqual(['dca', 'drift_band_rebalance']);
    expect(compiled.slices).toHaveLength(2);
    expect(compiled.slices[1].kind).toBe('portfolio');
    if (compiled.slices[1].kind === 'portfolio') {
      expect(compiled.slices[1].portfolio.name).toBe('Portfolio C');
      expect(compiled.slices[1].portfolio.strategies).toHaveLength(2);
      expect(compiled.slices[1].portfolio.strategies?.[0].kind).toBe('trend_following');
      expect(compiled.slices[1].portfolio.strategies?.[1]).toEqual({
        kind: 'drift_band_rebalance',
        name: 'Drift Band ±5%',
        threshold_pct: 5,
      });
    }
  });

  it('detects containment and cascades immutable child replacements through nested portfolio trees', () => {
    const portB: Portfolio = {
      name: 'B',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    };
    const portA: Portfolio = {
      name: 'A',
      slices: [{ kind: 'portfolio', portfolio: portB, weight: 100 }],
    };

    expect(portfolioContainsKey(portA, portfolioKey(portA))).toBe(true);
    expect(portfolioContainsKey(portA, portfolioKey(portB))).toBe(true);
    expect(portfolioContainsKey(portB, portfolioKey(portA))).toBe(false);

    const portBUpdated: Portfolio = {
      name: 'B Updated',
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 50 },
        { kind: 'ticker', symbol: 'GLD', weight: 50 },
      ],
    };
    const portAUpdated = replacePortfolioInTree(portA, portfolioKey(portB), portBUpdated);
    expect(computePortfolioLeafAllocations(portAUpdated)).toEqual([
      { ticker: 'GLD', weight: 50 },
      { ticker: 'SPY', weight: 50 },
    ]);
  });

  it('persists Drift Band and Time-Based rebalance strategies and compiles them cleanly', () => {
    const store = createMemoryStorage();
    const { items: afterDrift, saved: drift } = upsertStrategy([], {
      kind: 'drift_band_rebalance',
      name: 'Drift ±3%',
      threshold_pct: 3,
    });
    const { items: all, saved: timeBased } = upsertStrategy(afterDrift, {
      kind: 'time_based_rebalance',
      name: 'Quarterly Rebalance',
      schedule: { mode: 'calendar', cadence: 'quarterly' },
    });

    persistStrategies(all, store);
    const loaded = loadStrategies(store);
    expect(loaded).toHaveLength(2);
    expect(loaded[0]).toEqual({
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    });
    expect(loaded[1]).toEqual({
      kind: 'time_based_rebalance',
      name: 'Rebalance Quarterly',
      schedule: { mode: 'calendar', cadence: 'quarterly' },
    });

    const compiled = compileBacktestToPortfolioSpec({
      portfolio: {
        name: 'Time Rebalanced',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
      overlay_strategies: [drift, timeBased],
    });

    expect(compiled.strategies?.map((s) => s.kind)).toEqual([
      'drift_band_rebalance',
      'time_based_rebalance',
    ]);
  });

  it('persists and formats Risk Parity and Volatility Targeting strategies in localStorage', () => {
    const store = createMemoryStorage();
    const { items: afterRp } = upsertStrategy([], {
      kind: 'risk_parity',
      name: 'Risk Parity 63d',
      vol_lookback_days: 63,
      check_frequency: 'weekly',
    });
    const { items: all } = upsertStrategy(afterRp, {
      kind: 'volatility_targeting',
      name: 'Vol Target 15%',
      target_vol_pct: 15,
      vol_lookback_days: 63,
      target_mode: 'breadth_scaled',
      check_frequency: 'weekly',
    });

    persistStrategies(all, store);
    const loaded = loadStrategies(store);
    expect(loaded).toHaveLength(2);
    expect(loaded[0]).toEqual({
      kind: 'risk_parity',
      name: 'Risk Parity 63d Weekly',
      vol_lookback_days: 63,
      check_frequency: 'weekly',
    });
    expect(loaded[1]).toEqual({
      kind: 'volatility_targeting',
      name: 'Vol Target 15% 63d Weekly Breadth',
      target_vol_pct: 15,
      vol_lookback_days: 63,
      target_mode: 'breadth_scaled',
      check_frequency: 'weekly',
    });
    expect(formatStrategySummary(loaded[0])).toContain('63d');
    expect(formatStrategySummary(loaded[1])).toContain('15%');
  });

  it('generates deterministic strategy names for all strategy variants', () => {
    expect(
      formatStrategyName({ kind: 'drift_band_rebalance', name: '', threshold_pct: 3 })
    ).toBe('Drift Band ±3%');
    expect(
      formatStrategyName({
        kind: 'time_based_rebalance',
        name: '',
        schedule: { mode: 'calendar', cadence: 'quarterly' },
      })
    ).toBe('Rebalance Quarterly');
    expect(
      formatStrategyName({
        kind: 'time_based_rebalance',
        name: '',
        schedule: { mode: 'interval', start_date: '2024-01-01', interval_days: 30 },
      })
    ).toBe('Rebalance Every 30d');
    expect(
      formatStrategyName({
        kind: 'risk_parity',
        name: '',
        vol_lookback_days: 63,
        check_frequency: 'weekly',
      })
    ).toBe('Risk Parity 63d Weekly');
    expect(
      formatStrategyName({
        kind: 'trend_following',
        name: '',
        fast_lookback_days: 21,
        slow_lookback_days: 126,
        check_frequency: 'weekly',
        cash_ticker: null,
      })
    ).toBe('Trend 21/126d Weekly');
    expect(
      formatStrategyName({
        kind: 'dca',
        name: '',
        direction: 'contribute',
        amount: 100,
        frequency: 'weekly',
      })
    ).toBe('DCA +$100 Weekly');
    expect(
      formatStrategyName({
        kind: 'volatility_targeting',
        name: '',
        target_vol_pct: 15,
        vol_lookback_days: 63,
        target_mode: 'breadth_scaled',
        check_frequency: 'weekly',
      })
    ).toBe('Vol Target 15% 63d Weekly Breadth');
    expect(
      formatStrategyName({
        kind: 'leverage',
        name: '',
        mode: { mode: 'fixed_ratio', target_leverage: 1.5, check_frequency: 'monthly' },
        borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
      })
    ).toBe('Fixed Leverage 1.5x Monthly (^IRX + 1.5%)');
    expect(
      formatStrategyName({
        kind: 'leverage',
        name: '',
        mode: { mode: 'fixed_debt', debt_amount: 5000, check_frequency: 'quarterly' },
        borrow_rate: { kind: 'fixed', rate_pct: 6.5 },
      })
    ).toBe('Fixed Debt $5,000 Quarterly (6.5% fixed)');
    expect(
      formatStrategyName({
        kind: 'leverage',
        name: '',
        mode: { mode: 'max_leverage', max_leverage: 2 },
        borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
      })
    ).toBe('Max Leverage 2x (^IRX + 1.5%)');
  });

  it('validates, persists, and formats short tags for all Leverage strategy modes', () => {
    const store = createMemoryStorage();
    const fixedRatio: Strategy = {
      kind: 'leverage',
      name: 'ignored',
      mode: { mode: 'fixed_ratio', target_leverage: 1.5, check_frequency: 'monthly' },
      borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
    };
    const fixedDebt: Strategy = {
      kind: 'leverage',
      name: 'ignored',
      mode: { mode: 'fixed_debt', debt_amount: 5000, check_frequency: 'weekly' },
      borrow_rate: { kind: 'fixed', rate_pct: 6.5 },
    };
    const maxLev: Strategy = {
      kind: 'leverage',
      name: 'ignored',
      mode: { mode: 'max_leverage', max_leverage: 2 },
      borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
    };

    expect(isValidStrategy(fixedRatio)).toBe(true);
    expect(isValidStrategy(fixedDebt)).toBe(true);
    expect(isValidStrategy(maxLev)).toBe(true);
    expect(
      isValidStrategy({
        kind: 'leverage',
        name: 'bad',
        mode: { mode: 'fixed_ratio', target_leverage: 10, check_frequency: 'monthly' },
        borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
      })
    ).toBe(false);

    let items: Strategy[] = [];
    items = upsertStrategy(items, fixedRatio).items;
    items = upsertStrategy(items, fixedDebt).items;
    items = upsertStrategy(items, maxLev).items;
    persistStrategies(items, store);

    const loaded = loadStrategies(store);
    expect(loaded).toHaveLength(3);
    expect(formatShortStrategyTag(loaded[0])).toBe('1.5x lev');
    expect(formatShortStrategyTag(loaded[1])).toBe('$5,000 debt');
    expect(formatShortStrategyTag(loaded[2])).toBe('max 2x lev');
    expect(formatStrategySummary(loaded[0])).toBe('Fixed Leverage · 1.5x · monthly · ^IRX + 1.5%');
    expect(formatStrategySummary(loaded[1])).toBe('Fixed Debt · $5,000 · weekly · 6.5% fixed');
    expect(formatStrategySummary(loaded[2])).toBe('Max Leverage · up to 2x · ^IRX + 1.5%');
  });

  it('deduplicates legacy strategies that normalize to the same deterministic name and builds an ID remap table', () => {
    const store = createMemoryStorage();
    store.setItem(
      STRATEGIES_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'strat-1',
          spec: { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
          saved_at: 1,
        },
        {
          id: 'strat-2',
          spec: { kind: 'drift_band_rebalance', name: 'Rebalance Drift ±3%', threshold_pct: 3 },
          saved_at: 2,
        },
        {
          id: 'strat-3',
          spec: {
            kind: 'volatility_targeting',
            name: 'Vol Target 15%',
            target_vol_pct: 15,
            vol_lookback_days: 63,
            target_mode: 'breadth_scaled',
            check_frequency: 'weekly',
          },
          saved_at: 3,
        },
        {
          id: 'strat-4',
          spec: {
            kind: 'volatility_targeting',
            name: 'Vol Target 15% Custom',
            target_vol_pct: 15,
            vol_lookback_days: 63,
            target_mode: 'breadth_scaled',
            check_frequency: 'weekly',
          },
          saved_at: 4,
        },
      ])
    );

    const migrated = loadStrategiesWithMigration(store);
    expect(migrated.changed).toBe(true);
    expect(migrated.strategies).toHaveLength(2);
    expect(migrated.strategies.map((s) => s.name)).toEqual([
      'Drift Band ±3%',
      'Vol Target 15% 63d Weekly Breadth',
    ]);
    expect(migrated.legacyById.get('strat-2')).toEqual(migrated.strategies[0]);

    const deduped = dedupeStrategies([
      { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
      { kind: 'drift_band_rebalance', name: 'Rebalance Drift ±3%', threshold_pct: 3 },
    ]);
    expect(deduped.changed).toBe(true);
    expect(deduped.strategies).toHaveLength(1);
    expect(deduped.strategies[0].name).toBe('Drift Band ±3%');
  });

  it('formats portfolio display names from base name plus abbreviated strategy tags in canonical order', () => {
    const dcaWeekly = {
      kind: 'dca' as const,
      name: 'Weekly +$100 Contribution',
      direction: 'contribute' as const,
      amount: 100,
      frequency: 'weekly' as const,
    };
    const drift3 = {
      kind: 'drift_band_rebalance' as const,
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const rp = {
      kind: 'risk_parity' as const,
      name: 'Risk Parity 63d',
      vol_lookback_days: 63,
      check_frequency: 'weekly' as const,
    };
    const trend = {
      kind: 'trend_following' as const,
      name: 'Dual Trend 21/126',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly' as const,
      cash_ticker: null,
    };
    const vt = {
      kind: 'volatility_targeting' as const,
      name: 'Vol Target 15%',
      target_vol_pct: 15,
      vol_lookback_days: 63,
      target_mode: 'breadth_scaled' as const,
      check_frequency: 'weekly' as const,
    };
    const withdrawMonthly = {
      kind: 'dca' as const,
      name: 'Monthly -$500 Withdrawal',
      direction: 'withdraw' as const,
      amount: 500,
      frequency: 'monthly' as const,
    };
    const quarterlyRebal = {
      kind: 'time_based_rebalance' as const,
      name: 'Quarterly Rebalance',
      schedule: { mode: 'calendar' as const, cadence: 'quarterly' as const },
    };

    expect(formatShortStrategyTag(dcaWeekly)).toBe('$100/week');
    expect(formatShortStrategyTag(drift3)).toBe('±3% rebalance');
    expect(formatShortStrategyTag(withdrawMonthly)).toBe('-$500/mo');
    expect(formatShortStrategyTag(quarterlyRebal)).toBe('quarterly rebalance');

    // Order-independent canonical formatting: DCA first, then Risk Parity -> Trend -> Vol -> Rebalance
    expect(formatPortfolioDisplayName('Kai Wealth', [drift3, dcaWeekly])).toBe(
      'Kai Wealth $100/week ±3% rebalance'
    );
    expect(formatPortfolioDisplayName('Kai Wealth', [dcaWeekly, drift3])).toBe(
      'Kai Wealth $100/week ±3% rebalance'
    );
    expect(formatPortfolioDisplayName('Kai Wealth', [])).toBe('Kai Wealth');
    expect(formatPortfolioDisplayName('Prometheus', [vt, trend, rp])).toBe(
      'Prometheus RP 63d Trend 21/126 15% vol'
    );
    expect(formatPortfolioDisplayName('Retirement', [quarterlyRebal, withdrawMonthly])).toBe(
      'Retirement -$500/mo quarterly rebalance'
    );

    expect(
      formatBacktestLabel({
        portfolio: { name: 'Kai Wealth', slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }] },
        overlay_strategies: [drift3, dcaWeekly],
      })
    ).toBe('Kai Wealth $100/week ±3% rebalance');
  });

  it('compiles Backtest specs with portfolio native strategies before overlays and omits native strategies from display names', () => {
    const rp: Strategy = {
      kind: 'risk_parity',
      name: 'Risk Parity 63d Weekly',
      vol_lookback_days: 63,
      check_frequency: 'weekly',
    };
    const trend: Strategy = {
      kind: 'trend_following',
      name: 'Trend 21/126d Weekly',
      fast_lookback_days: 21,
      slow_lookback_days: 126,
      check_frequency: 'weekly',
      cash_ticker: null,
    };
    const dca: Strategy = {
      kind: 'dca',
      name: 'DCA +$100 Weekly',
      direction: 'contribute',
      amount: 100,
      frequency: 'weekly',
    };
    const drift: Strategy = {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };

    const prometheus: Portfolio = {
      name: 'Prometheus Full Trend',
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 60 },
        { kind: 'ticker', symbol: 'GLD', weight: 40 },
      ],
      strategies: [rp, trend],
    };
    const razor: Portfolio = {
      name: 'Razor Sharpe',
      slices: [{ kind: 'ticker', symbol: 'DBMF', weight: 100 }],
    };
    const blend: Portfolio = {
      name: '80/20 Blend',
      slices: [
        { kind: 'portfolio', portfolio: razor, weight: 80 },
        { kind: 'portfolio', portfolio: prometheus, weight: 20 },
      ],
    };

    const promSpec = compileBacktestToPortfolioSpec({
      portfolio: prometheus,
      overlay_strategies: [dca, drift],
    });
    expect(promSpec.strategies?.map((s) => s.name)).toEqual([
      'Risk Parity 63d Weekly',
      'Trend 21/126d Weekly',
      'DCA +$100 Weekly',
      'Drift Band ±3%',
    ]);

    expect(formatBacktestLabel({ portfolio: prometheus, overlay_strategies: [] })).toBe(
      'Prometheus Full Trend'
    );
    expect(
      formatBacktestLabel({ portfolio: prometheus, overlay_strategies: [dca, drift] })
    ).toBe('Prometheus Full Trend $100/week ±3% rebalance');

    const blendSpec = compileBacktestToPortfolioSpec({
      portfolio: blend,
      overlay_strategies: [drift],
    });
    expect(blendSpec.strategies?.map((s) => s.name)).toEqual(['Drift Band ±3%']);
    const promSlice = blendSpec.slices.find(
      (s) => s.kind === 'portfolio' && s.portfolio.name === 'Prometheus Full Trend'
    );
    expect(promSlice?.kind).toBe('portfolio');
    if (promSlice?.kind === 'portfolio') {
      expect(promSlice.portfolio.strategies?.map((s) => s.name)).toEqual([
        'Risk Parity 63d Weekly',
        'Trend 21/126d Weekly',
      ]);
    }
  });

  it('computes a canonical spec key that changes on nested child or strategy edits but ignores cosmetic renames', () => {
    const childV1: Portfolio = {
      name: 'Trend Sleeve',
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 60 },
        { kind: 'ticker', symbol: 'GLD', weight: 40 },
      ],
    };
    const parent: Portfolio = {
      name: '80/20 Blend',
      slices: [
        { kind: 'ticker', symbol: 'VTI', weight: 80 },
        { kind: 'portfolio', portfolio: childV1, weight: 20 },
      ],
    };
    const runParams = { initial_capital: 10000, risk_free_rate: { kind: 'historical' as const } };

    const keyV1 = computeBacktestSpecKey(
      compileBacktestToPortfolioSpec({ portfolio: parent, overlay_strategies: [] }),
      runParams
    );

    // Pure rename of child or parent must NOT change the simulation cache key
    const childRenamed: Portfolio = { ...childV1, name: 'Prometheus Sleeve Renamed' };
    const parentRenamed: Portfolio = {
      name: 'Renamed Blend',
      slices: [
        { kind: 'ticker', symbol: 'VTI', weight: 80 },
        { kind: 'portfolio', portfolio: childRenamed, weight: 20 },
      ],
    };
    const keyRenamed = computeBacktestSpecKey(
      compileBacktestToPortfolioSpec({ portfolio: parentRenamed, overlay_strategies: [] }),
      runParams
    );
    expect(keyRenamed).toBe(keyV1);

    // Editing a nested child allocation MUST produce a new cache key for the parent backtest
    const childEdited: Portfolio = {
      name: childV1.name,
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 50 },
        { kind: 'ticker', symbol: 'GLD', weight: 50 },
      ],
    };
    const parentWithEditedChild = replacePortfolioInTree(parent, portfolioKey(childV1), childEdited);
    const keyChildEdited = computeBacktestSpecKey(
      compileBacktestToPortfolioSpec({ portfolio: parentWithEditedChild, overlay_strategies: [] }),
      runParams
    );
    expect(keyChildEdited).not.toBe(keyV1);

    // Leaf allocations derived directly from canonical `slices` reflect the edited child
    expect(computePortfolioLeafAllocations(parentWithEditedChild)).toEqual([
      { ticker: 'VTI', weight: 80 },
      { ticker: 'GLD', weight: 10 },
      { ticker: 'SPY', weight: 10 },
    ]);
  });

  it('imports shared portfolios with inline 1-ticker strategy slices without cluttering top-level saved portfolios', () => {
    const vtTrend: Strategy = {
      kind: 'trend_following',
      name: 'Trend 50/200d Monthly',
      fast_lookback_days: 50,
      slow_lookback_days: 200,
      check_frequency: 'monthly',
      cash_ticker: null,
    };
    const ibitTrend: Strategy = {
      kind: 'trend_following',
      name: 'Trend 10/50d Daily',
      fast_lookback_days: 10,
      slow_lookback_days: 50,
      check_frequency: 'daily',
      cash_ticker: null,
    };
    const sharedSpec: Portfolio = {
      name: 'Multi-TF Trend',
      slices: [
        {
          kind: 'portfolio',
          weight: 80,
          portfolio: {
            name: 'VT',
            slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
            strategies: [vtTrend],
          },
        },
        {
          kind: 'portfolio',
          weight: 20,
          portfolio: {
            name: 'IBIT',
            slices: [{ kind: 'ticker', symbol: 'IBIT', weight: 100 }],
            strategies: [ibitTrend],
          },
        },
      ],
    };

    const imported = importSharedPortfolioSpec(sharedSpec, { overlay_strategies: [] }, [], []);
    // Only the parent portfolio is added to Saved Portfolios; inline 1-ticker sleeves stay embedded
    expect(imported.portfolios.map((p) => p.name)).toEqual(['Multi-TF Trend']);
    // Both slice-level strategies are imported into Saved Strategies
    expect(imported.strategies.map((s) => s.name)).toEqual([
      'Trend 50/200d Monthly',
      'Trend 10/50d Daily',
    ]);
    expect(imported.portfolio.slices).toHaveLength(2);
  });

  it('validates, keys, and formats Dividend Reinvestment (Water-Fill and DRIP) strategies deterministically', () => {
    const waterFill: Strategy = {
      kind: 'dividend_reinvestment',
      name: 'Custom Ignored',
      policy: 'water_fill',
    };
    expect(isValidStrategy(waterFill)).toBe(true);
    expect(strategyKey(waterFill)).toBe('dividend_reinvestment:water_fill');
    expect(formatStrategyName(waterFill)).toBe('Dividend Reinvestment (Water-Fill)');
    expect(formatStrategySummary(waterFill)).toMatch(/water-fill underweight slices/i);
    expect(formatPortfolioDisplayName('Slow & Steady', [waterFill])).toBe(
      'Slow & Steady Div Water-Fill'
    );

    const drip: Strategy = {
      kind: 'dividend_reinvestment',
      name: 'Custom Ignored',
      policy: 'drip',
    };
    expect(isValidStrategy(drip)).toBe(true);
    expect(strategyKey(drip)).toBe('dividend_reinvestment:drip');
    expect(formatStrategyName(drip)).toBe('Dividend Reinvestment (DRIP)');
    expect(formatStrategySummary(drip)).toMatch(/reinvest in same equity \(drip\)/i);
    expect(formatPortfolioDisplayName('Slow & Steady', [drip])).toBe('Slow & Steady DRIP');
  });

  it('validates, keys, and formats Annual Tax Drag strategies deterministically', () => {
    const taxDrag: Strategy = {
      kind: 'tax_drag',
      name: 'Custom Ignored',
      lot_method: 'hifo',
      short_term_rate_pct: 37,
      long_term_rate_pct: 20,
      dividend_rate_pct: 15,
    };
    expect(isValidStrategy(taxDrag)).toBe(true);
    expect(
      isValidStrategy({
        ...taxDrag,
        short_term_rate_pct: 101,
      })
    ).toBe(false);
    expect(strategyKey(taxDrag)).toBe('tax_drag:hifo:37:20:15');
    expect(formatStrategyName(taxDrag)).toBe('Tax Drag (HIFO 37/20/15%)');
    expect(formatStrategySummary(taxDrag)).toMatch(/HIFO.*37% ST.*20% LT.*15% Div/i);
    expect(formatPortfolioDisplayName('Basic Trend Following', [taxDrag])).toBe(
      'Basic Trend Following Tax 37/20/15%'
    );
  });
});
