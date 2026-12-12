import { deflateSync } from 'fflate';
import { describe, expect, it } from 'vitest';
import {
  STRAT_DCA_WEEKLY_100,
  STRAT_DRIFT_3,
  STRAT_RP_63_WEEKLY,
  STRAT_TREND_21_126_WEEKLY,
  STRAT_VOL_15_63_WEEKLY_BREADTH,
} from '../test/fixtures';
import {
  buildChartSearchParams,
  decodeCustomPortfolioParam,
  DEFAULT_VISIBLE_SERIES,
  encodeCustomPortfolioParam,
  parseBacktestTabFromPathname,
  parseChartUrlState,
  parsePageFromPathname,
  pathForBacktestTab,
  pathForPage,
} from './chartUrlState';
import { backtestKey, type Backtest, type Portfolio } from './portfolioStore';
import { importSharedPortfolioSpec, type Strategy } from './strategyStore';

describe('parseChartUrlState', () => {
  it('defaults to only VT visible with AOR, SPY, and QQQ hidden and linear scale', () => {
    const state = parseChartUrlState('');
    expect(state.hasSeriesParam).toBe(false);
    expect(state.scale).toBe('linear');
    expect(state.showRebalances).toBe(true);
    expect(DEFAULT_VISIBLE_SERIES).toEqual(['VT']);
    for (const key of DEFAULT_VISIBLE_SERIES) {
      expect(state.hidden[key]).toBeFalsy();
    }
    expect(state.hidden.AOR).toBe(true);
    expect(state.hidden.SPY).toBe(true);
    expect(state.hidden.QQQ).toBe(true);
  });

  it('parses ?data (and legacy ?series), log scale, and disabled ticks while ignoring legacy portfolio slot', () => {
    const state = parseChartUrlState('?data=spy,qqq,portfolio&scale=log&ticks=0');
    expect(state.hasSeriesParam).toBe(true);
    expect(state.scale).toBe('log');
    expect(state.showRebalances).toBe(false);
    expect(state.hidden.SPY).toBeFalsy();
    expect(state.hidden.QQQ).toBeFalsy();
    expect(state.hidden.VT).toBe(true);
    expect(state.benchmarkTickers).toEqual(['SPY', 'QQQ']);

    // Backwards-compatible decoding of legacy ?series=... links
    const legacy = parseChartUrlState('?series=spy');
    expect(legacy.hasSeriesParam).toBe(true);
    expect(legacy.hidden.SPY).toBeFalsy();
    expect(legacy.hidden.VT).toBe(true);
  });

  it('maps URL paths for /, /backtest, /portfolios, and /strategies', () => {
    expect(parsePageFromPathname('/')).toBe('backtest');
    expect(parsePageFromPathname('/backtest')).toBe('backtest');
    expect(parsePageFromPathname('/backtest/chart')).toBe('backtest');
    expect(parsePageFromPathname('/backtest/data')).toBe('backtest');
    expect(parsePageFromPathname('/portfolios')).toBe('portfolios');
    expect(parsePageFromPathname('/portfolios/')).toBe('portfolios');
    expect(parsePageFromPathname('/strategies')).toBe('strategies');
    expect(parsePageFromPathname('/unknown')).toBe('backtest');

    expect(pathForPage('backtest')).toBe('/backtest');
    expect(pathForPage('portfolios')).toBe('/portfolios');
    expect(pathForPage('strategies')).toBe('/strategies');

    expect(parseBacktestTabFromPathname('/')).toBe('chart');
    expect(parseBacktestTabFromPathname('/backtest')).toBe('chart');
    expect(parseBacktestTabFromPathname('/backtest/chart')).toBe('chart');
    expect(parseBacktestTabFromPathname('/backtest/chart/')).toBe('chart');
    expect(parseBacktestTabFromPathname('/backtest/data')).toBe('data');
    expect(parseBacktestTabFromPathname('/backtest/DATA/')).toBe('data');

    expect(pathForBacktestTab('chart')).toBe('/backtest/chart');
    expect(pathForBacktestTab('data')).toBe('/backtest/data');
  });
});

describe('buildChartSearchParams', () => {
  it('encodes visible series, scale, and ticks into a pure alphanumeric ?d= param with zero percent-encoding', () => {
    const params = buildChartSearchParams(
      ['portfolio', 'AOR', 'VT', 'SPY'],
      { portfolio: false, AOR: false, VT: true, SPY: false },
      'log',
      false
    );
    const dVal = params.get('d') ?? '';
    expect(dVal).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(params.toString()).not.toContain('%');
    expect(params.get('data')).toBeNull();
    expect(params.get('series')).toBeNull();

    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.hasSeriesParam).toBe(true);
    expect(parsed.hidden.AOR).toBeFalsy();
    expect(parsed.hidden.SPY).toBeFalsy();
    expect(parsed.hidden.VT).toBe(true);
    expect(parsed.scale).toBe('log');
    expect(parsed.showRebalances).toBe(false);

    const defaultParams = buildChartSearchParams(
      ['portfolio', 'VT'],
      { portfolio: true, VT: true },
      'linear',
      true
    );
    expect(defaultParams.toString()).toBe('');
  });

  it('encodes visible custom backtests in compressed ?d= without %3A/%2C and omits hidden ones', () => {
    const kaiPortfolio: Portfolio = {
      name: 'Kai Wealth — Core',
      slices: [
        { kind: 'ticker', symbol: 'JAAA', weight: 55 },
        { kind: 'ticker', symbol: 'GLDM', weight: 15 },
        { kind: 'ticker', symbol: 'DBMF', weight: 12 },
        { kind: 'ticker', symbol: 'SPMO', weight: 10 },
        { kind: 'ticker', symbol: 'BTAL', weight: 8 },
      ],
    };
    const hiddenPortfolio: Portfolio = {
      name: 'Hidden Mix',
      slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
    };
    const drift3: Strategy = {
      kind: 'drift_band_rebalance',
      name: 'Drift Band ±3%',
      threshold_pct: 3,
    };
    const backtests: Backtest[] = [
      {
        portfolio: kaiPortfolio,
        overlay_strategies: [drift3],
        initial_capital: 10000,
        risk_free_rate: { kind: 'fixed', rate_pct: 4.5 },
        align_to_benchmarks: true,
        start_date: '2022-01-01',
        end_date: null,
      },
      {
        portfolio: hiddenPortfolio,
        overlay_strategies: [],
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        align_to_benchmarks: true,
        start_date: null,
        end_date: null,
      },
    ];
    const bt1Key = backtestKey(backtests[0]);
    const bt2Key = backtestKey(backtests[1]);

    const params = buildChartSearchParams(
      ['portfolio', 'AOR', 'VT', bt1Key, bt2Key],
      { portfolio: true, AOR: true, VT: false, [bt1Key]: false, [bt2Key]: true },
      'linear',
      true,
      undefined,
      backtests
    );

    const dValue = params.get('d') ?? '';
    expect(dValue).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(params.toString()).not.toContain('%3A');
    expect(params.toString()).not.toContain('%2C');

    // Round-trip via parseChartUrlState preserves built-in visibility + UTF-8 custom backtest
    const reparsed = parseChartUrlState(`?${params.toString()}`);
    expect(reparsed.hasSeriesParam).toBe(true);
    expect(reparsed.hidden.VT).toBeFalsy();
    expect(reparsed.hidden.AOR).toBe(true);
    expect(reparsed.portfolios).toHaveLength(1);
    expect(reparsed.portfolios[0]).toEqual({
      name: 'Kai Wealth — Core',
      allocations: [
        { ticker: 'JAAA', weight: 55 },
        { ticker: 'GLDM', weight: 15 },
        { ticker: 'DBMF', weight: 12 },
        { ticker: 'SPMO', weight: 10 },
        { ticker: 'BTAL', weight: 8 },
      ],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'fixed', rate_pct: 4.5 },
      align_to_benchmarks: true,
      start_date: '2022-01-01',
      end_date: null,
      overlay_strategies: [
        { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
      ],
    });
  });

  it('supports custom-only ?series links and safely ignores malformed custom tokens', () => {
    const token = encodeCustomPortfolioParam({
      name: 'Only Custom',
      allocations: [
        { ticker: 'SPY', weight: 60 },
        { ticker: 'TLT', weight: 40 },
      ],
      rebalance_threshold_pct: null,
      initial_capital: 25000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: false,
      start_date: null,
      end_date: null,
    });

    const parsed = parseChartUrlState(`?data=${token},c:not-valid-base64!!!`);
    expect(parsed.hasSeriesParam).toBe(true);
    expect(parsed.hidden.SPY).toBe(true);
    expect(parsed.hidden.VT).toBe(true);
    expect(parsed.portfolios).toHaveLength(1);
    expect(parsed.portfolios[0].name).toBe('Only Custom');
    expect(parsed.portfolios[0].rebalance_threshold_pct).toBeNull();
    expect(parsed.portfolios[0].initial_capital).toBe(25000);
    expect(parsed.portfolios[0].align_to_benchmarks).toBe(false);

    // Rejects invalid tickers or weights not summing to 100
    expect(decodeCustomPortfolioParam('c:invalid')).toBeNull();
    const badWeights = encodeCustomPortfolioParam({
      name: 'Bad',
      allocations: [{ ticker: 'SPY', weight: 50 }],
      rebalance_threshold_pct: 3,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    expect(decodeCustomPortfolioParam(badWeights)).toBeNull();
  });

  it('round-trips recursive sub-portfolios and composable strategies in ?series tokens', () => {
    const token = encodeCustomPortfolioParam({
      name: '80/20 Razor + Prometheus',
      allocations: [
        { ticker: 'SPY', weight: 60 },
        { ticker: 'GLD', weight: 40 },
      ],
      rebalance_threshold_pct: 3,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
      portfolio: {
        name: '80/20 Razor + Prometheus',
        strategies: [{ kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 }],
        slices: [
          { kind: 'ticker', symbol: 'SPY', weight: 80 },
          {
            kind: 'portfolio',
            weight: 20,
            portfolio: {
              name: 'Prometheus Trend',
              slices: [
                { kind: 'ticker', symbol: 'SPY', weight: 50 },
                { kind: 'ticker', symbol: 'GLD', weight: 50 },
              ],
              strategies: [
                {
                  kind: 'risk_parity',
                  name: 'Risk Parity 63d',
                  vol_lookback_days: 63,
                  check_frequency: 'weekly',
                },
                {
                  kind: 'trend_following',
                  name: 'Dual Trend 21/126',
                  fast_lookback_days: 21,
                  slow_lookback_days: 126,
                  check_frequency: 'weekly',
                  cash_ticker: null,
                },
                {
                  kind: 'volatility_targeting',
                  name: 'Vol Target 15%',
                  target_vol_pct: 15,
                  vol_lookback_days: 63,
                  target_mode: 'breadth_scaled',
                  check_frequency: 'weekly',
                },
              ],
            },
          },
        ],
      },
    });

    const decoded = decodeCustomPortfolioParam(token);
    expect(decoded).not.toBeNull();
    expect(decoded?.portfolio?.name).toBe('80/20 Razor + Prometheus');
    expect(decoded?.portfolio?.slices).toHaveLength(2);
    const sub = decoded?.portfolio?.slices[1];
    expect(sub?.kind).toBe('portfolio');
    if (sub?.kind === 'portfolio') {
      expect(sub.portfolio.strategies?.map((s) => s.kind)).toEqual([
        'risk_parity',
        'trend_following',
        'volatility_targeting',
      ]);
    }
  });

  it('round-trips graph start and end date range inside compressed ?d= query params', () => {
    const params = buildChartSearchParams(
      ['portfolio', 'VT', 'AOR', 'SPY', 'QQQ'],
      { portfolio: true, VT: true, AOR: true, SPY: false, QQQ: true },
      'linear',
      true,
      { startDate: '2018-01-01', endDate: '2023-12-31' }
    );
    expect(params.get('d')).toMatch(/^[A-Za-z0-9_-]+$/);

    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.startDate).toBe('2018-01-01');
    expect(parsed.endDate).toBe('2023-12-31');

    // Ignores malformed dates
    const bad = parseChartUrlState('?data=SPY&start=not-a-date&end=2023-99');
    expect(bad.startDate).toBeNull();
    expect(bad.endDate).toBeNull();
  });

  it('compresses a 3-portfolio link (including Prometheus strategies) under 800 chars with no percent-encoding', () => {
    const sDrift = STRAT_DRIFT_3;
    const sRp = STRAT_RP_63_WEEKLY;
    const sTrend = STRAT_TREND_21_126_WEEKLY;
    const sVol = STRAT_VOL_15_63_WEEKLY_BREADTH;
    const kaiPortfolio: Portfolio = {
      name: 'Kai Wealth',
      slices: [
        { kind: 'ticker', symbol: 'JAAA', weight: 40 },
        { kind: 'ticker', symbol: 'CLSE', weight: 15 },
        { kind: 'ticker', symbol: 'DBMF', weight: 15 },
        { kind: 'ticker', symbol: 'BTAL', weight: 10 },
        { kind: 'ticker', symbol: 'GLDM', weight: 10 },
        { kind: 'ticker', symbol: 'SPMO', weight: 10 },
      ],
    };
    const razorPortfolio: Portfolio = {
      name: 'Razor Sharpe',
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
    const trendPortfolio: Portfolio = {
      name: 'Basic Trend Following',
      slices: [
        { kind: 'ticker', symbol: 'VT', weight: 60 },
        { kind: 'ticker', symbol: 'USFR', weight: 15 },
        { kind: 'ticker', symbol: 'GLDM', weight: 15 },
        { kind: 'ticker', symbol: 'IBIT', weight: 10 },
      ],
      strategies: [sRp, sTrend, sVol],
    };
    const backtests: Backtest[] = [
      {
        portfolio: kaiPortfolio,
        overlay_strategies: [sDrift],
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        align_to_benchmarks: true,
        start_date: null,
        end_date: null,
      },
      {
        portfolio: razorPortfolio,
        overlay_strategies: [sDrift],
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        align_to_benchmarks: true,
        start_date: null,
        end_date: null,
      },
      {
        portfolio: trendPortfolio,
        overlay_strategies: [],
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        align_to_benchmarks: true,
        start_date: null,
        end_date: null,
      },
    ];

    const params = buildChartSearchParams(
      ['portfolio', 'VT', 'AOR', 'SPY', 'QQQ', ...backtests.map(backtestKey)],
      { portfolio: true, VT: true, AOR: true, SPY: true, QQQ: true },
      'linear',
      true,
      undefined,
      backtests
    );
    const fullUrl = `https://app.portfolio-backtester.workers.dev/backtest?${params.toString()}`;
    expect(fullUrl.length).toBeLessThan(800);
    expect(params.toString()).not.toContain('%');

    const reparsed = parseChartUrlState(`?${params.toString()}`);
    expect(reparsed.portfolios).toHaveLength(3);
    expect(reparsed.portfolios[0].name).toBe('Kai Wealth');
    expect(reparsed.portfolios[0].overlay_strategies).toHaveLength(1);
    expect(reparsed.portfolios[2].name).toBe('Basic Trend Following');
    expect(reparsed.portfolios[2].portfolio?.strategies).toHaveLength(3);
    expect(reparsed.portfolios[2].overlay_strategies).toEqual([]);
  });

  it('round-trips Backtest URLs preserving native portfolio strategies separately from overlay strategies', () => {
    const rp = STRAT_RP_63_WEEKLY;
    const dca = STRAT_DCA_WEEKLY_100;
    const portfolio: Portfolio = {
      name: 'Prometheus Full Trend',
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 60 },
        { kind: 'ticker', symbol: 'GLD', weight: 40 },
      ],
      strategies: [rp],
    };
    const backtest: Backtest = {
      portfolio,
      overlay_strategies: [dca],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const params = buildChartSearchParams(['VT'], { VT: true }, 'linear', true, undefined, [
      backtest,
    ]);
    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.portfolios).toHaveLength(1);
    const decoded = parsed.portfolios[0];
    expect(decoded.portfolio?.strategies?.map((s) => s.name)).toEqual([
      'Risk Parity 63d Weekly',
    ]);
    expect(decoded.overlay_strategies?.map((s) => s.name)).toEqual(['DCA +$100 Weekly']);

    const imported = importSharedPortfolioSpec(
      decoded.portfolio!,
      {
        overlay_strategies: decoded.overlay_strategies,
      },
      [],
      []
    );
    expect(imported.portfolio.strategies).toHaveLength(1);
    expect(imported.overlayStrategies).toHaveLength(1);
    expect(imported.portfolio.strategies![0]).not.toEqual(imported.overlayStrategies[0]);
  });

  it('round-trips an explicitly selected benchmark or custom backtest in ?d= and omits it when unselected or hidden', () => {
    const btA = {
      portfolio: {
        name: 'Alpha',
        slices: [{ kind: 'ticker' as const, symbol: 'QQQ', weight: 100 }],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' as const },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };
    const btB = {
      portfolio: {
        name: 'Beta',
        slices: [{ kind: 'ticker' as const, symbol: 'TLT', weight: 100 }],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' as const },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };
    const keyB = backtestKey(btB);

    // No explicit selection -> selectedSeries is null
    const paramsDefault = buildChartSearchParams(
      ['VT', 'SPY'],
      { SPY: true },
      'linear',
      true,
      undefined,
      [btA, btB],
      null
    );
    expect(parseChartUrlState(`?${paramsDefault.toString()}`).selectedSeries).toBeNull();

    // Selecting a visible custom backtest round-trips by index into `c`
    const paramsCustom = buildChartSearchParams(
      ['VT', 'SPY'],
      { SPY: true },
      'linear',
      true,
      undefined,
      [btA, btB],
      keyB
    );
    expect(parseChartUrlState(`?${paramsCustom.toString()}`).selectedSeries).toEqual({
      kind: 'custom',
      index: 1,
    });

    // Selecting a visible built-in benchmark round-trips by ticker
    const paramsBench = buildChartSearchParams(
      ['VT', 'SPY'],
      { SPY: true },
      'linear',
      true,
      undefined,
      [btA, btB],
      'VT'
    );
    expect(parseChartUrlState(`?${paramsBench.toString()}`).selectedSeries).toEqual({
      kind: 'benchmark',
      ticker: 'VT',
    });

    // Hidden selection is omitted so stale/hidden keys never get encoded
    const paramsHidden = buildChartSearchParams(
      ['VT', 'SPY'],
      { SPY: true },
      'linear',
      true,
      undefined,
      [btA, btB],
      'SPY'
    );
    expect(parseChartUrlState(`?${paramsHidden.toString()}`).selectedSeries).toBeNull();
  });

  it('aborts streaming decompression of oversized ?d= payloads before full expansion', () => {
    const oversizedJson = JSON.stringify({
      v: 1,
      b: ['VT'],
      pad: 'A'.repeat(65_536),
    });
    const compressed = deflateSync(new TextEncoder().encode(oversizedJson), { level: 9 });
    // Tiny compressed payload (~100 bytes) that would expand to >64 KiB (> 32 KiB cap)
    expect(compressed.byteLength).toBeLessThan(512);
    let binary = '';
    for (const byte of compressed) binary += String.fromCharCode(byte);
    const b64url = btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');

    const parsed = parseChartUrlState(`?d=${b64url}`);
    expect(parsed.hasSeriesParam).toBe(false);
    expect(parsed.portfolios).toEqual([]);
  });

  it('round-trips Dividend Reinvestment (DRIP) strategies in compressed ?d= URLs', () => {
    const bt: Backtest = {
      portfolio: {
        name: 'Income Mix',
        slices: [
          { kind: 'ticker', symbol: 'JAAA', weight: 50 },
          { kind: 'ticker', symbol: 'VT', weight: 50 },
        ],
      },
      overlay_strategies: [
        { kind: 'dividend_reinvestment', name: 'Dividend Reinvestment (DRIP)', policy: 'drip' },
      ],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const params = buildChartSearchParams(['VT'], { VT: true }, 'linear', true, undefined, [bt]);
    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.portfolios).toHaveLength(1);
    expect(parsed.portfolios[0].overlay_strategies).toEqual([
      { kind: 'dividend_reinvestment', name: 'Dividend Reinvestment (DRIP)', policy: 'drip' },
    ]);

    const wfBt: Backtest = {
      ...bt,
      overlay_strategies: [
        {
          kind: 'dividend_reinvestment',
          name: 'Dividend Reinvestment (Water-Fill)',
          policy: 'water_fill',
        },
      ],
    };
    const wfParams = buildChartSearchParams(['VT'], { VT: true }, 'linear', true, undefined, [
      wfBt,
    ]);
    const wfParsed = parseChartUrlState(`?${wfParams.toString()}`);
    expect(wfParsed.portfolios[0].overlay_strategies).toEqual([
      {
        kind: 'dividend_reinvestment',
        name: 'Dividend Reinvestment (Water-Fill)',
        policy: 'water_fill',
      },
    ]);
  });

  it('round-trips Leverage strategies (Fixed Ratio, Fixed Debt, Max Leverage) in ?d= share URLs', () => {
    const bt: Backtest = {
      portfolio: {
        name: 'Levered VT',
        slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
        strategies: [
          {
            kind: 'volatility_targeting',
            name: 'Vol Target 15% 63d Weekly Breadth',
            target_vol_pct: 15,
            vol_lookback_days: 63,
            target_mode: 'breadth_scaled',
            check_frequency: 'weekly',
          },
          {
            kind: 'leverage',
            name: 'Max Leverage 2x (^IRX + 1.5%)',
            mode: { mode: 'max_leverage', max_leverage: 2 },
            borrow_rate: { kind: 'risk_free_plus_spread', spread_pct: 1.5 },
          },
        ],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const fixedDebtBt: Backtest = {
      portfolio: {
        name: 'Fixed Debt VT',
        slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
      },
      overlay_strategies: [
        {
          kind: 'leverage',
          name: 'Fixed Debt $5,000 Monthly (6.5% fixed)',
          mode: { mode: 'fixed_debt', debt_amount: 5000, check_frequency: 'monthly' },
          borrow_rate: { kind: 'fixed', rate_pct: 6.5 },
        },
      ],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const params = buildChartSearchParams(['VT'], { VT: false }, 'linear', true, undefined, [
      bt,
      fixedDebtBt,
    ]);
    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.portfolios).toHaveLength(2);
    expect(parsed.portfolios[0].portfolio?.strategies).toEqual(bt.portfolio.strategies);
    expect(parsed.portfolios[1].overlay_strategies).toEqual(fixedDebtBt.overlay_strategies);
  });

  it('round-trips arbitrary custom benchmark tickers and supports zero benchmarks in ?d=', () => {
    const withCustomBench = buildChartSearchParams(['VTI'], { VTI: false }, 'linear', true);
    const parsedCustom = parseChartUrlState(`?${withCustomBench.toString()}`);
    expect(parsedCustom.benchmarkTicker).toBe('VTI');
    expect(parsedCustom.hidden.VTI).toBeFalsy();

    const withHyphenTicker = buildChartSearchParams(['BRK-B'], { 'BRK-B': false }, 'linear', true);
    const parsedHyphen = parseChartUrlState(`?${withHyphenTicker.toString()}`);
    expect(parsedHyphen.benchmarkTicker).toBe('BRK-B');

    const emptyDefaults = parseChartUrlState('');
    expect(emptyDefaults.benchmarkTicker).toBe('VT');

    const customOnlyBt: Backtest = {
      portfolio: {
        name: 'No Benchmark Mix',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };
    const noBenchParams = buildChartSearchParams([], {}, 'linear', true, undefined, [customOnlyBt]);
    const parsedNoBench = parseChartUrlState(`?${noBenchParams.toString()}`);
    expect(parsedNoBench.benchmarkTicker).toBeNull();
    expect(parsedNoBench.benchmarkTickers).toEqual([]);
    expect(parsedNoBench.portfolios).toHaveLength(1);

    // Round-trips multiple active benchmarks and per-backtest benchmark_ticker cleanly
    const spyBenchBt: Backtest = {
      ...customOnlyBt,
      benchmark_ticker: 'SPY',
    };
    const multiBenchParams = buildChartSearchParams(
      ['VT', 'SPY'],
      { VT: false, SPY: false },
      'linear',
      true,
      undefined,
      [customOnlyBt, spyBenchBt]
    );
    const parsedMulti = parseChartUrlState(`?${multiBenchParams.toString()}`);
    expect(parsedMulti.benchmarkTickers).toEqual(['VT', 'SPY']);
    expect(parsedMulti.portfolios[0].benchmark_ticker).toBeUndefined();
    expect(parsedMulti.portfolios[1].benchmark_ticker).toBe('SPY');
  });

  it('round-trips active chart strategyFilter via ?d= and defaults to null when omitted', () => {
    expect(parseChartUrlState('').strategyFilter).toBeNull();

    const bt: Backtest = {
      portfolio: {
        name: 'Trend Core',
        slices: [{ kind: 'ticker', symbol: 'SPY', weight: 100 }],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const withoutFilter = buildChartSearchParams(
      ['VT'],
      { VT: false },
      'linear',
      true,
      undefined,
      [bt],
      null,
      null
    );
    expect(parseChartUrlState(`?${withoutFilter.toString()}`).strategyFilter).toBeNull();

    const withFilter = buildChartSearchParams(
      ['VT'],
      { VT: false },
      'linear',
      true,
      undefined,
      [bt],
      null,
      'Trend 21/126d Weekly'
    );
    expect(parseChartUrlState(`?${withFilter.toString()}`).strategyFilter).toBe(
      'Trend 21/126d Weekly'
    );

    const blankFilter = buildChartSearchParams(
      ['VT'],
      { VT: false },
      'linear',
      true,
      undefined,
      [bt],
      null,
      '   '
    );
    expect(parseChartUrlState(`?${blankFilter.toString()}`).strategyFilter).toBeNull();
  });

  it('round-trips on-chain crypto tickers (Base, Robinhood, and case-sensitive Solana) in ?d= URLs', () => {
    const onChainBt: Backtest = {
      portfolio: {
        name: 'On-Chain Trio',
        slices: [
          {
            kind: 'ticker',
            symbol: 'Base:0x7afE438411ee3959C7De6f7fB76bf9C769320bA3',
            weight: 40,
          },
          {
            kind: 'ticker',
            symbol: 'sol:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v',
            weight: 30,
          },
          {
            kind: 'ticker',
            symbol: 'rh:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca',
            weight: 30,
          },
        ],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const params = buildChartSearchParams(['VT'], { VT: false }, 'linear', true, undefined, [
      onChainBt,
    ]);
    const parsed = parseChartUrlState(`?${params.toString()}`);
    expect(parsed.portfolios).toHaveLength(1);
    expect(parsed.portfolios[0].allocations).toEqual([
      { ticker: 'base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3', weight: 40 },
      { ticker: 'robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca', weight: 30 },
      { ticker: 'solana:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v', weight: 30 },
    ]);
  });
});
