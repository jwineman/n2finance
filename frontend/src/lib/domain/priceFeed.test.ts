import { describe, expect, it } from 'vitest';
import { buildChartSearchParams, parseChartUrlState } from '../chartUrlState';
import { isValidTickerSymbol, normalizeTickerSymbol } from '../tickerSymbol';
import { computeBacktestSpecKey } from './backtest';
import {
  applyPriceFeedOverride,
  BUILT_IN_STORED_INDEXES,
  DEFAULT_PRICE_FEEDS,
  formatPriceFeedSummary,
  loadPriceFeedOverrides,
  MAX_USER_PORTFOLIO_BACKFILLS,
  persistPriceFeedOverrides,
  removeOrDisablePriceFeed,
  resetPriceFeedToDefault,
  resolveEffectivePriceFeeds,
  sanitizePriceFeedOverrides,
  validatePriceFeedOverride,
} from './priceFeed';

describe('priceFeed domain & DefiLlama ticker normalization', () => {
  it('validates and normalizes direct DefiLlama CoinGecko IDs', () => {
    expect(isValidTickerSymbol('dl:coingecko:bitcoin')).toBe(true);
    expect(isValidTickerSymbol('coingecko:hyperliquid')).toBe(true);
    expect(isValidTickerSymbol('defillama:coingecko:aerodrome-finance')).toBe(true);
    expect(normalizeTickerSymbol('coingecko:HyperLiquid')).toBe('dl:coingecko:hyperliquid');
    expect(isValidTickerSymbol('dl:coingecko:bad id!')).toBe(false);
    expect(isValidTickerSymbol('dl:unknown:foo')).toBe(false);
  });

  it('validates overrides, rejects self-references and cycles, and strips redundant defaults', () => {
    const selfRef = validatePriceFeedOverride({}, 'GLDM', {
      kind: 'proxy',
      source_symbol: 'GLDM',
    });
    expect(selfRef.ok).toBe(false);

    const step1 = applyPriceFeedOverride({}, 'AAA', {
      kind: 'proxy',
      source_symbol: 'BBB',
    });
    const cyclic = validatePriceFeedOverride(step1, 'BBB', {
      kind: 'stitch',
      source: { kind: 'ticker', symbol: 'AAA' },
      label: 'AAA',
      fee_drag_bps: 0,
      boundary: { kind: 'live_inception' },
    });
    expect(cyclic.ok).toBe(false);
    if (!cyclic.ok) {
      expect(cyclic.error).toMatch(/cyclic/i);
    }

    // Saving a rule identical to the built-in default collapses back to empty overrides
    const redundant = applyPriceFeedOverride(
      { GLDM: { kind: 'direct' } },
      'GLDM',
      DEFAULT_PRICE_FEEDS.GLDM
    );
    expect(redundant).toEqual({});
  });

  it('disables built-in defaults as direct overrides, deletes custom rules, and restores defaults', () => {
    const withCustom = applyPriceFeedOverride({}, 'HYPE', {
      kind: 'proxy',
      source_symbol: 'dl:coingecko:hyperliquid',
      label: 'Hyperliquid',
    });
    const disabledDefault = removeOrDisablePriceFeed(withCustom, 'GLDM');
    expect(disabledDefault.GLDM).toEqual({ kind: 'direct' });

    const effective = resolveEffectivePriceFeeds(disabledDefault);
    expect(effective[0]).toMatchObject({ ticker: 'HYPE', status: 'custom' });
    expect(effective.find((e) => e.ticker === 'GLDM')).toMatchObject({
      ticker: 'GLDM',
      status: 'disabled',
    });

    const deletedCustom = removeOrDisablePriceFeed(disabledDefault, 'HYPE');
    expect(deletedCustom.HYPE).toBeUndefined();

    const restored = resetPriceFeedToDefault(deletedCustom, 'GLDM');
    expect(restored).toEqual({});
  });

  it('persists overrides to storage, changes backtest specKey, and round-trips through ?d= URL', () => {
    const overrides = applyPriceFeedOverride({}, 'IBIT', {
      kind: 'stitch',
      source: { kind: 'ticker', symbol: 'BTC-USD' },
      label: 'BTC-USD',
      fee_drag_bps: 25,
      boundary: { kind: 'before_date', date: '2024-01-11' },
    });

    const memStorage = new Map<string, string>();
    const fakeStorage = {
      getItem: (k: string) => memStorage.get(k) ?? null,
      setItem: (k: string, v: string) => {
        memStorage.set(k, v);
      },
      removeItem: (k: string) => {
        memStorage.delete(k);
      },
    } as unknown as Storage;

    persistPriceFeedOverrides(overrides, fakeStorage);
    expect(loadPriceFeedOverrides(fakeStorage)).toEqual(overrides);

    const spec = {
      name: 'IBIT Only',
      slices: [{ kind: 'ticker' as const, symbol: 'IBIT', weight: 100 }],
    };
    const keyDefault = computeBacktestSpecKey(spec, {
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
    });
    const keyWithFeeds = computeBacktestSpecKey(spec, {
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      price_feeds: overrides,
    });
    expect(keyDefault).not.toBe(keyWithFeeds);

    const params = buildChartSearchParams(
      ['VT'],
      {},
      'linear',
      true,
      undefined,
      [],
      null,
      null,
      overrides
    );
    const decoded = parseChartUrlState(`?${params.toString()}`);
    expect(decoded.priceFeedOverrides).toEqual(overrides);
  });

  it('defines DBMF as a staggered synthetic portfolio with negative fee addback and drops IDX-SGCTA', () => {
    expect(BUILT_IN_STORED_INDEXES.some((idx) => idx.symbol === 'IDX-SGCTA')).toBe(false);

    const dbmf = DEFAULT_PRICE_FEEDS.DBMF;
    expect(dbmf).toMatchObject({
      kind: 'stitch',
      fee_drag_bps: -75,
      source: {
        kind: 'portfolio',
        inception_mode: 'available_slices',
      },
    });
    expect(formatPriceFeedSummary(dbmf)).toMatch(
      /CTA Mutual Fund Basket \(1\.35x\) · staggered inception.*before live inception · \+75 bps\/yr fee addback/i
    );

    const validNegative = validatePriceFeedOverride({}, 'CTA', {
      kind: 'stitch',
      source: {
        kind: 'portfolio',
        portfolio: {
          name: 'Mini CTA',
          slices: [
            { kind: 'ticker', symbol: 'RYMFX', weight: 50 },
            { kind: 'ticker', symbol: 'AQMIX', weight: 50 },
          ],
        },
        inception_mode: 'available_slices',
      },
      label: 'Mini CTA',
      fee_drag_bps: -75,
      boundary: { kind: 'live_inception' },
    });
    expect(validNegative.ok).toBe(true);
    if (validNegative.ok && validNegative.normalizedRule.kind === 'stitch') {
      expect(validNegative.normalizedRule.fee_drag_bps).toBe(-75);
      expect(validNegative.normalizedRule.source).toMatchObject({
        kind: 'portfolio',
        inception_mode: 'available_slices',
      });
    }

    const tooNegative = validatePriceFeedOverride({}, 'CTA', {
      kind: 'stitch',
      source: { kind: 'ticker', symbol: 'RYMFX' },
      label: 'RYMFX',
      fee_drag_bps: -3000,
      boundary: { kind: 'live_inception' },
    });
    expect(tooNegative.ok).toBe(false);

    // common_start is omitted on normalization so it matches wire defaults
    const commonStart = validatePriceFeedOverride({}, 'CTA', {
      kind: 'stitch',
      source: {
        kind: 'portfolio',
        portfolio: {
          name: 'Mini CTA',
          slices: [{ kind: 'ticker', symbol: 'RYMFX', weight: 100 }],
        },
        inception_mode: 'common_start',
      },
      label: 'Mini CTA',
      fee_drag_bps: 0,
      boundary: { kind: 'live_inception' },
    });
    expect(commonStart.ok).toBe(true);
    if (
      commonStart.ok &&
      commonStart.normalizedRule.kind === 'stitch' &&
      commonStart.normalizedRule.source.kind === 'portfolio'
    ) {
      expect(commonStart.normalizedRule.source.inception_mode).toBeUndefined();
    }
  });

  it('rejects prototype network aliases, ^IRX overrides, impossible dates, cash_ticker cycles, and diamond DFS blowup', () => {
    // Prototype-chain keys must never pass isValidTickerSymbol
    expect(isValidTickerSymbol('constructor:0x0000000000000000000000000000000000000000')).toBe(
      false
    );
    expect(isValidTickerSymbol('__proto__:0x0000000000000000000000000000000000000000')).toBe(false);
    expect(
      isValidTickerSymbol(
        'https://dexscreener.com/constructor/0x0000000000000000000000000000000000000000'
      )
    ).toBe(false);

    // ^IRX cannot be overridden
    const irxRes = validatePriceFeedOverride({}, '^IRX', {
      kind: 'proxy',
      source_symbol: 'BTC-USD',
    });
    expect(irxRes.ok).toBe(false);

    // Impossible calendar date must be rejected
    const badDate = validatePriceFeedOverride({}, 'IBIT', {
      kind: 'stitch',
      source: { kind: 'ticker', symbol: 'BTC-USD' },
      label: 'BTC-USD',
      fee_drag_bps: 0,
      boundary: { kind: 'before_date', date: '2024-02-31' },
    });
    expect(badDate.ok).toBe(false);

    // TrendFollowing cash_ticker self-reference must be rejected
    const cashCycle = validatePriceFeedOverride({}, 'MYETF', {
      kind: 'stitch',
      source: {
        kind: 'portfolio',
        portfolio: {
          name: 'Trend Cash Self',
          slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
          strategies: [
            {
              kind: 'trend_following',
              name: 'SMA 200',
              fast_lookback_days: 1,
              slow_lookback_days: 200,
              check_frequency: 'monthly',
              cash_ticker: 'MYETF',
            },
          ],
        },
      },
      label: 'Trend Cash Self',
      fee_drag_bps: 0,
      boundary: { kind: 'live_inception' },
    });
    expect(cashCycle.ok).toBe(false);

    // Duplicate/oversized slices in untrusted ?d= payload must be dropped cleanly & fast
    const repeatedSlices = Array.from({ length: 180 }, () => ({
      kind: 'ticker' as const,
      symbol: 'T2',
      weight: 100 / 180,
    }));
    const sanitized = sanitizePriceFeedOverrides({
      T1: {
        kind: 'stitch',
        source: { kind: 'portfolio', portfolio: { name: 'Dupes', slices: repeatedSlices } },
        label: 'Dupes',
        fee_drag_bps: 0,
        boundary: { kind: 'live_inception' },
      },
      '^IRX': { kind: 'proxy', source_symbol: 'SPY' },
    });
    expect(sanitized).toEqual({});

    // Cap on custom synthetic portfolio backfills matches backend
    const manyPortfolios: Record<string, unknown> = {};
    for (let i = 0; i <= MAX_USER_PORTFOLIO_BACKFILLS + 2; i += 1) {
      manyPortfolios[`SYN${i}`] = {
        kind: 'stitch',
        source: {
          kind: 'portfolio',
          portfolio: {
            name: `Basket ${i}`,
            slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
          },
        },
        label: `Basket ${i}`,
        fee_drag_bps: 0,
        boundary: { kind: 'live_inception' },
      };
    }
    const capped = sanitizePriceFeedOverrides(manyPortfolios);
    expect(Object.keys(capped).length).toBe(MAX_USER_PORTFOLIO_BACKFILLS);
  });
});
