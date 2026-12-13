import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App, { DEFAULT_RISK_FREE_RATE_PCT } from './App';
import { runBacktest } from './api';
import {
  buildChartSearchParams,
  encodeCustomPortfolioParam,
  parseChartUrlState,
} from './lib/chartUrlState';
import { backtestKey, PORTFOLIOS_STORAGE_KEY, type Backtest } from './lib/portfolioStore';
import {
  computePortfolioLeafAllocations,
  STRATEGIES_STORAGE_KEY,
} from './lib/strategyStore';
import { makeMetrics } from './test/fixtures';
import type { BacktestRequest, BacktestResponse, Portfolio } from './types';

vi.mock('./api', () => ({
  runBacktest: vi.fn(),
}));

function makeResponseFor(req: BacktestRequest): BacktestResponse {
  const allocations = computePortfolioLeafAllocations(req.portfolio);
  const label = allocations.map((a) => `${a.weight}% ${a.ticker}`).join(' / ');
  const strategyNames = (req.portfolio.strategies ?? []).map((s) => s.name);
  return {
    start_date: '2024-01-02',
    end_date: '2024-01-04',
    trading_days: 3,
    years: 1,
    initial_capital: req.initial_capital,
    risk_free_rate: req.risk_free_rate,
    risk_free_rate_pct:
      req.risk_free_rate.kind === 'fixed'
        ? req.risk_free_rate.rate_pct
        : DEFAULT_RISK_FREE_RATE_PCT,
    limiting_ticker: allocations[0]?.ticker ?? 'VT',
    ticker_coverage: allocations.map((a) => ({
      ticker: a.ticker,
      proxy_ticker: null,
      name: a.ticker,
      first_date: '2024-01-02',
      last_date: '2024-01-04',
      total_rows: 3,
      origin: 'cache',
    })),
    portfolio: {
      label,
      allocations,
      ...(strategyNames.length > 0 ? { strategies: strategyNames } : {}),
      rebalance_count: 1,
      rebalance_events: [
        {
          date: '2024-01-03',
          portfolio_value: 10400,
          triggers: [
            { kind: 'drift_band', ticker: allocations[0]?.ticker ?? 'VTI', drift_pct: 3.4 },
          ],
          weights_before: Object.fromEntries(
            allocations.map((a, idx) => [a.ticker, idx === 0 ? a.weight + 3.4 : a.weight])
          ),
          weights_after: Object.fromEntries(allocations.map((a) => [a.ticker, a.weight])),
        },
      ],
      expense_ratio_pct: 0.05,
      metrics: makeMetrics(),
    },
    benchmarks: [
      {
        ticker: 'VT',
        label: 'Global Stock Market',
        description: 'VT · Vanguard Total World Stock ETF',
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        same_window: true,
        expense_ratio_pct: 0.06,
        metrics: makeMetrics({ sharpe_ratio: 0.8 }),
        allocations: [{ ticker: 'VT', weight: 100 }],
      },
      {
        ticker: 'SPY',
        label: 'S&P 500',
        description: 'SPY · SPDR S&P 500 ETF Trust',
        start_date: '2024-01-02',
        end_date: '2024-01-04',
        same_window: true,
        expense_ratio_pct: 0.09,
        metrics: makeMetrics({ sharpe_ratio: 1.5 }),
        allocations: [{ ticker: 'SPY', weight: 100 }],
      },
    ],
    series: [
      { date: '2024-01-02', value: 10000, dd: 0 },
      { date: '2024-01-03', value: 10400, dd: 0 },
      { date: '2024-01-04', value: 10200, dd: -0.019 },
    ],
  };
}

describe('App navigation, portfolios, strategies, and chart workflows', () => {
  const mockedRunBacktest = vi.mocked(runBacktest);

  beforeEach(() => {
    window.localStorage.clear();
    // Default isolated workflow tests to a benchmark-only URL so they start with a clean slate;
    // the empty-URL starter-prepopulation test explicitly resets to '/'.
    window.history.replaceState(null, '', '/?data=VT');
    mockedRunBacktest.mockReset();
    mockedRunBacktest.mockImplementation(async (req) => makeResponseFor(req));
  });

  it('bootstraps the default VT benchmark via POST /api/backtest without hardcoded AOR/SPY/QQQ and defaults RF to historical ^IRX', async () => {
    const user = userEvent.setup();
    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })).toHaveAttribute(
      'aria-pressed',
      'true'
    );
    expect(within(toggleGroup).queryByRole('button', { name: 'S&P 500' })).not.toBeInTheDocument();
    expect(
      within(toggleGroup).queryByRole('button', { name: /AOR|Nasdaq/i })
    ).not.toBeInTheDocument();
    expect(screen.getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(screen.queryByText(/\bRf:/i)).not.toBeInTheDocument();
    expect(mockedRunBacktest).toHaveBeenCalledTimes(1);
    expect(mockedRunBacktest).toHaveBeenCalledWith(
      expect.objectContaining({
        portfolio: {
          name: 'VT',
          slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
          strategies: [],
        },
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        include_benchmarks: false,
      })
    );

    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    expect(screen.getByLabelText(/^benchmark ticker$/i)).toHaveValue('VT');
    const rfInput = screen.getByLabelText(/risk-free rate/i);
    expect(rfInput).toHaveValue(DEFAULT_RISK_FREE_RATE_PCT);
    expect(rfInput).toBeDisabled();

    await user.click(screen.getByRole('button', { name: /^fixed$/i }));
    expect(rfInput).toBeEnabled();
  });

  it('navigates via the left sidebar to create Portfolios keyed by (name, allocation) and Strategies, then tests them on Backtest', async () => {
    const user = userEvent.setup();
    render(<App />);

    await screen.findByRole('group', { name: /chart series toggles/i });
    expect(screen.getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(screen.queryByText(/\bRf:/i)).not.toBeInTheDocument();
    const nav = screen.getByRole('navigation', { name: /main navigation/i });

    // 1. Go to Portfolios page (/portfolios) and save "Kai Wealth" (60/20/20 VTI/VXUS/BND)
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    expect(window.location.pathname).toBe('/portfolios');
    await user.click(await screen.findByRole('button', { name: /^create portfolio$/i }));
    await user.type(screen.getByLabelText(/portfolio name/i), 'Kai Wealth');
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    // Submitting "Kai Wealth" again with the SAME allocation does NOT create a new object
    await user.click(screen.getByRole('button', { name: /^create portfolio$/i }));
    await user.type(screen.getByLabelText(/portfolio name/i), 'Kai Wealth');
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));
    let storedPortfolios = JSON.parse(
      window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
    );
    expect(storedPortfolios.map((p: { name: string }) => p.name)).toEqual(['Kai Wealth']);

    // Submitting "Kai Wealth" with a DIFFERENT allocation shows an error and does NOT save a duplicate
    await user.click(screen.getByRole('button', { name: /^create portfolio$/i }));
    await user.type(screen.getByLabelText(/portfolio name/i), 'Kai Wealth');
    const ticker1 = screen.getByLabelText('Ticker 1');
    await user.clear(ticker1);
    await user.type(ticker1, 'SPY');
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    expect(screen.getByRole('alert')).toHaveTextContent(/already exists with different allocations/i);
    storedPortfolios = JSON.parse(
      window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
    );
    expect(storedPortfolios.map((p: { name: string }) => p.name)).toEqual(['Kai Wealth']);

    // Giving the different allocation a distinct name succeeds
    const nameInput = screen.getByLabelText(/portfolio name/i);
    await user.clear(nameInput);
    await user.type(nameInput, 'Kai SPY Tilt');
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    storedPortfolios = JSON.parse(
      window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
    );
    expect(storedPortfolios.map((p: { name: string }) => p.name)).toEqual([
      'Kai Wealth',
      'Kai SPY Tilt',
    ]);

    // 2. Go to Strategies page (/strategies) and create a weekly $100 DCA and ±3% drift rebalance
    await user.click(within(nav).getByRole('link', { name: /strategies/i }));
    expect(window.location.pathname).toBe('/strategies');
    await user.click(await screen.findByRole('button', { name: /^create strategy$/i }));
    await user.type(screen.getByLabelText(/drift threshold/i), '3');
    await user.click(screen.getByRole('button', { name: /save strategy/i }));

    await user.click(screen.getByRole('button', { name: /^create strategy$/i }));
    await user.selectOptions(screen.getByLabelText(/strategy type/i), 'dca');
    const amtInput = screen.getByLabelText(/amount/i);
    await user.clear(amtInput);
    await user.type(amtInput, '100');
    await user.selectOptions(screen.getByLabelText(/frequency/i), 'weekly');
    await user.click(screen.getByRole('button', { name: /save strategy/i }));

    // 3. Return to Backtest page (/backtest) -> pick "Kai Wealth" (base portfolio with no strategies)
    await user.click(within(nav).getByRole('link', { name: /backtest/i }));
    expect(window.location.pathname).toBe('/backtest');
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));

    const savedPortfoliosGroup = screen.getByRole('group', { name: /saved portfolios/i });
    await user.click(within(savedPortfoliosGroup).getByRole('button', { name: /^kai wealth 60%/i }));

    // Both newly created strategies were auto-attached; test with both -> "Kai Wealth $100/week ±3% rebalance"
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Kai Wealth $100/week ±3% rebalance' })
      ).toBeInTheDocument();
    });

    // Detach both strategies and test "Kai Wealth" -> reuses the base "Kai Wealth" without duplicating it
    await user.click(screen.getByRole('button', { name: 'Drift Band ±3%' }));
    await user.click(screen.getByRole('button', { name: 'DCA +$100 Weekly' }));
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'Kai Wealth' })).toBeInTheDocument();
    });
    // Still only ONE "Kai Wealth" preset in the portfolio picker (deduplicated by name + allocation)
    expect(
      within(savedPortfoliosGroup).getAllByRole('button', { name: /^kai wealth 60%/i })
    ).toHaveLength(1);

    // Strategy pills in Create Backtest only attach/detach overlays — never render a delete X
    expect(
      screen.queryByRole('button', { name: /remove saved strategy dca \+\$100 weekly/i })
    ).not.toBeInTheDocument();
    const remainingStrats = JSON.parse(
      window.localStorage.getItem(STRATEGIES_STORAGE_KEY) ?? '[]'
    );
    expect(remainingStrats).toHaveLength(2);
  });

  it('loads only benchmarks on empty URL even when localStorage has saved portfolios, and only loads URL portfolios when present', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-1',
          name: 'Saved Cash Cushion',
          allocations: [
            { ticker: 'SGOV', weight: 60 },
            { ticker: 'SPY', weight: 40 },
          ],
          rebalance_threshold_pct: 3,
          initial_capital: 10000,
          risk_free_rate_pct: 0,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1_700_000_000_000,
        },
      ])
    );

    render(<App />);

    // Benchmark-only URL -> ONLY the active benchmark appears in the chart toggles (no localStorage portfolios or extra benchmarks)
    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(
      within(toggleGroup).queryByRole('button', { name: /saved cash cushion/i })
    ).not.toBeInTheDocument();
    expect(within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })).toBeInTheDocument();
    expect(within(toggleGroup).queryByRole('button', { name: 'S&P 500' })).not.toBeInTheDocument();

    // Base portfolio preset in Create Backtest still shows the saved portfolio cleanly (no strategies, no delete X)
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    const portfoliosGroup = screen.getByRole('group', { name: /saved portfolios/i });
    expect(
      within(portfoliosGroup).getByRole('button', { name: /^saved cash cushion/i })
    ).toBeInTheDocument();
    expect(within(portfoliosGroup).queryByText(/±3% rebalance/i)).not.toBeInTheDocument();
    expect(
      within(portfoliosGroup).queryByRole('button', { name: /remove saved portfolio/i })
    ).not.toBeInTheDocument();

    // Running Test adds it to the chart toggles; clicking X removes it without deleting the underlying portfolio
    await user.click(screen.getByRole('button', { name: /^test$/i }));
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Saved Cash Cushion' })
      ).toHaveAttribute('aria-pressed', 'true');
    });
    // Switch to Data tab to inspect Saved Cash Cushion in Performance vs. Benchmarks
    await user.click(screen.getByRole('tab', { name: /^data$/i }));
    const metricsTable = screen.getByRole('table', { name: /performance vs\. benchmarks/i });
    expect(within(metricsTable).getByText('Saved Cash Cushion')).toBeInTheDocument();

    // Switch back to Chart tab to remove Saved Cash Cushion from the chart pills
    await user.click(screen.getByRole('tab', { name: /^chart$/i }));
    const chartToggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await user.click(
      within(chartToggleGroup).getByRole('button', { name: /remove saved cash cushion/i })
    );
    expect(
      within(chartToggleGroup).queryByRole('button', { name: 'Saved Cash Cushion' })
    ).not.toBeInTheDocument();

    // Underlying portfolio is still preserved on the /portfolios page until explicitly X'd there
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    expect(screen.getByText('Saved Cash Cushion')).toBeInTheDocument();

    // Deleting via X on the Portfolios page permanently deletes it from localStorage
    await user.click(
      screen.getByRole('button', { name: /remove saved portfolio saved cash cushion/i })
    );
    expect(screen.queryByText('Saved Cash Cushion')).not.toBeInTheDocument();
    expect(JSON.parse(window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]')).toEqual(
      []
    );
  });

  it('reflects enabled backtests in ?data across /backtest, /portfolios, and /strategies and restores shared links from any page', async () => {
    const user = userEvent.setup();
    const { unmount } = render(<App />);

    await screen.findByRole('group', { name: /chart series toggles/i });
    expect(screen.getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(screen.queryByText(/\bRf:/i)).not.toBeInTheDocument();

    // Run default Bogle 3-Fund from the Home Test panel
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      const params = new URLSearchParams(window.location.search);
      const dParam = params.get('d') ?? '';
      expect(dParam).toMatch(/^[A-Za-z0-9_-]+$/);
      expect(params.get('series')).toBeNull();
      const parsed = parseChartUrlState(window.location.search);
      expect(parsed.benchmarkTicker).toBe('VT');
      expect(parsed.hidden.VT).toBeFalsy();
      expect(parsed.portfolios).toHaveLength(1);
      expect(parsed.portfolios[0].name).toBe('Bogle 3-Fund');
    });

    // Navigating to /portfolios and /strategies preserves ?d=... so any page can be shared
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    expect(window.location.pathname).toBe('/portfolios');
    expect(new URLSearchParams(window.location.search).get('d')).toMatch(/^[A-Za-z0-9_-]+$/);

    await user.click(within(nav).getByRole('link', { name: /strategies/i }));
    expect(window.location.pathname).toBe('/strategies');
    expect(new URLSearchParams(window.location.search).get('d')).toMatch(/^[A-Za-z0-9_-]+$/);

    await user.click(within(nav).getByRole('link', { name: /backtest/i }));
    const togglesBack = await screen.findByRole('group', { name: /chart series toggles/i });
    await user.click(within(togglesBack).getByRole('button', { name: 'Global Stock Market' }));

    await waitFor(() => {
      const parsed = parseChartUrlState(window.location.search);
      expect(parsed.hidden.VT).toBe(true);
      expect(parsed.benchmarkTicker).toBeNull();
      expect(parsed.portfolios).toHaveLength(1);
    });

    await user.click(within(togglesBack).getByRole('button', { name: 'Bogle 3-Fund' }));
    await waitFor(() => {
      const parsed = parseChartUrlState(window.location.search);
      expect(parsed.portfolios).toHaveLength(0);
    });

    unmount();

    // Simulate opening a shared /strategies?data=... link on a fresh browser
    window.localStorage.clear();
    const sharedToken = encodeCustomPortfolioParam({
      name: 'Shared Friend Mix',
      allocations: [
        { ticker: 'SPY', weight: 70 },
        { ticker: 'GLDM', weight: 30 },
      ],
      rebalance_threshold_pct: 3,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
      portfolio: {
        name: 'Shared Friend Mix',
        slices: [
          { kind: 'ticker', symbol: 'SPY', weight: 70 },
          { kind: 'ticker', symbol: 'GLDM', weight: 30 },
        ],
        strategies: [
          { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
        ],
      },
    });
    window.history.replaceState(null, '', `/strategies?data=VT,${sharedToken}`);

    render(<App />);

    // Lands directly on Strategies page without importing strategies the user did not create
    expect(await screen.findByRole('heading', { name: /^strategies$/i })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /edit drift band ±3%/i })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /delete drift band ±3%/i })).not.toBeInTheDocument();

    // Navigating to /portfolios shows the imported portfolio
    const freshNav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(freshNav).getByRole('link', { name: /portfolios/i }));
    expect(await screen.findByText('Shared Friend Mix')).toBeInTheDocument();

    // Navigating to /backtest shows the enabled shared backtest on the chart with its strategy intact
    await user.click(within(freshNav).getByRole('link', { name: /backtest/i }));
    const freshToggles = await screen.findByRole('group', { name: /chart series toggles/i });
    await waitFor(() => {
      const sharedBtn = within(freshToggles).getByRole('button', {
        name: 'Shared Friend Mix ±3% rebalance',
      });
      expect(sharedBtn).toBeInTheDocument();
      expect(sharedBtn).toHaveAttribute('aria-pressed', 'true');
    });
    expect(within(freshToggles).getByRole('button', { name: 'Global Stock Market' })).toHaveAttribute(
      'aria-pressed',
      'true'
    );
    expect(within(freshToggles).queryByRole('button', { name: 'S&P 500' })).not.toBeInTheDocument();
  });

  it('selects the highest-Sharpe visible portfolio (not hidden Bogle 3-Fund) on custom-only ?series URLs', async () => {
    const user = userEvent.setup();
    mockedRunBacktest.mockImplementation(async (req): Promise<BacktestResponse> => {
      const base = makeResponseFor(req);
      const name = req.portfolio?.name ?? '';
      if (name === 'Lower Sharpe Mix') {
        base.portfolio.metrics = makeMetrics({ sharpe_ratio: 0.85, cagr: 0.08 });
      } else if (name === 'Highest Sharpe Mix') {
        base.portfolio.metrics = makeMetrics({ sharpe_ratio: 1.92, cagr: 0.14 });
      } else {
        base.portfolio.metrics = makeMetrics({ sharpe_ratio: 1.4, cagr: 0.11 });
      }
      return base;
    });

    const tokenA = encodeCustomPortfolioParam({
      name: 'Lower Sharpe Mix',
      allocations: [{ ticker: 'TLT', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    const tokenB = encodeCustomPortfolioParam({
      name: 'Highest Sharpe Mix',
      allocations: [{ ticker: 'GLDM', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/?data=${tokenA},${tokenB}`);

    render(<App />);

    await waitFor(() => {
      const rebalanceSection = screen.getByRole('region', { name: /rebalance event log/i });
      expect(rebalanceSection).toHaveTextContent('Highest Sharpe Mix');
      expect(rebalanceSection).not.toHaveTextContent('Bogle 3-Fund');
    });

    await user.click(screen.getByRole('tab', { name: /^data$/i }));
    const metricsTable = screen.getByRole('table', { name: /performance vs\. benchmarks/i });
    const firstRowLabel =
      within(metricsTable)
        .getAllByRole('row')
        .slice(1)[0].textContent ?? '';
    expect(firstRowLabel).toContain('Highest Sharpe Mix');
    expect(within(metricsTable).queryByText('Bogle 3-Fund')).not.toBeInTheDocument();
  });

  it('filters the graph date range client-side via EquityChart presets without re-calling /api/backtest', async () => {
    const user = userEvent.setup();
    const wideVtResp: BacktestResponse = {
      ...makeResponseFor({
        portfolio: {
          name: 'VT',
          slices: [{ kind: 'ticker', symbol: 'VT', weight: 100 }],
          strategies: [],
        },
        initial_capital: 10000,
        risk_free_rate: { kind: 'historical' },
        align_to_benchmarks: false,
        include_benchmarks: false,
        start_date: null,
        end_date: null,
      }),
      start_date: '2020-01-02',
      end_date: '2024-01-04',
      trading_days: 4,
      years: 4,
      series: [
        { date: '2020-01-02', value: 10000, dd: 0 },
        { date: '2022-01-03', value: 12000, dd: 0 },
        { date: '2023-01-04', value: 11000, dd: -0.083 },
        { date: '2024-01-04', value: 13500, dd: 0 },
      ],
    };
    mockedRunBacktest.mockResolvedValueOnce(wideVtResp);

    render(<App />);
    await screen.findByRole('group', { name: /chart date range/i });
    const backtestCallsAfterMount = mockedRunBacktest.mock.calls.length;

    await user.click(screen.getByRole('button', { name: '1Y' }));
    expect(mockedRunBacktest).toHaveBeenCalledTimes(backtestCallsAfterMount);

    await waitFor(() => {
      const parsed = parseChartUrlState(window.location.search);
      expect(parsed.startDate).toBe('2023-01-04');
      expect(screen.getByLabelText(/chart start date/i)).toHaveTextContent('2023-01-04');
    });
    await user.click(screen.getByRole('tab', { name: /^data$/i }));
    expect(screen.getByText(/2023-01-04 to 2024-01-04/)).toBeInTheDocument();
  });

  it('preserves an in-progress portfolio draft when navigating to Strategies to create a strategy and returning', async () => {
    const user = userEvent.setup();
    render(<App />);

    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));

    // Begin filling out a new portfolio draft
    await user.click(screen.getByRole('button', { name: /^create portfolio$/i }));
    const nameInput = screen.getByLabelText(/portfolio name/i);
    await user.type(nameInput, 'Prometheus Draft');
    const ticker1 = screen.getByLabelText('Ticker 1');
    await user.clear(ticker1);
    await user.type(ticker1, 'SPY');
    const weight1 = screen.getByLabelText('Weight 1');
    await user.clear(weight1);
    await user.type(weight1, '70');
    const weight2 = screen.getByLabelText('Weight 2');
    await user.clear(weight2);
    await user.type(weight2, '10');

    // Tab away to Strategies to create a built-in strategy
    await user.click(screen.getByRole('button', { name: /manage strategies/i }));
    expect(screen.getByRole('heading', { name: /^strategies$/i })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /^create strategy$/i }));
    await user.type(screen.getByLabelText(/drift threshold/i), '3');
    await user.click(screen.getByRole('button', { name: /save strategy/i }));

    // Return to Portfolios -> draft name and edited rows must still be preserved!
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('Prometheus Draft');
    expect(screen.getByLabelText('Ticker 1')).toHaveValue('SPY');
    expect(screen.getByLabelText('Weight 1')).toHaveValue(70);
    expect(screen.getByLabelText('Weight 2')).toHaveValue(10);

    // Newly created strategy is immediately available to attach to the preserved draft
    const builtInGroup = screen.getByRole('group', { name: /built-in portfolio strategies/i });
    const createdStrategyBtn = within(builtInGroup).getAllByRole('button')[0];
    await user.click(createdStrategyBtn);
    expect(createdStrategyBtn).toHaveAttribute('aria-pressed', 'true');

    // Saving resets the draft cleanly
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));
    expect(screen.getByLabelText(/portfolio name/i)).toHaveValue('');
    expect(screen.getByText('Prometheus Draft')).toBeInTheDocument();
  });

  it('automatically recalculates parent blended backtests when a nested child portfolio is edited', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-child',
          name: 'Trend Sleeve',
          allocations: [
            { ticker: 'SPY', weight: 60 },
            { ticker: 'GLD', weight: 40 },
          ],
          rebalance_threshold_pct: null,
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1,
        },
        {
          id: 'saved-parent',
          name: '80/20 Blended',
          allocations: [
            { ticker: 'VTI', weight: 80 },
            { ticker: 'SPY', weight: 12 },
            { ticker: 'GLD', weight: 8 },
          ],
          slices: [
            { kind: 'ticker', symbol: 'VTI', weight: 80 },
            { kind: 'portfolio', portfolio_id: 'saved-child', weight: 20 },
          ],
          rebalance_threshold_pct: null,
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 2,
        },
      ])
    );
    window.localStorage.setItem(
      'portfolio-backtester:saved-backtests:v1',
      JSON.stringify([
        {
          id: 'bt-blend',
          portfolio_id: 'saved-parent',
          overlay_strategy_ids: [],
          rebalance_threshold_pct: null,
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          use_historical_rf: true,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 2,
        },
      ])
    );

    render(<App />);
    await screen.findByRole('group', { name: /chart series toggles/i });
    expect(screen.getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(screen.queryByText(/\bRf:/i)).not.toBeInTheDocument();

    // Enable the blended portfolio on the chart via Create Backtest -> Test
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    const portfoliosGroup = screen.getByRole('group', { name: /saved portfolios/i });
    await user.click(within(portfoliosGroup).getByRole('button', { name: /^80\/20 blended/i }));
    await user.click(screen.getByRole('button', { name: /^test$/i }));
    await waitFor(() => {
      expect(
        within(screen.getByRole('group', { name: /chart series toggles/i })).getByRole('button', {
          name: '80/20 Blended',
        })
      ).toBeInTheDocument();
    });
    const callsBeforeEdit = mockedRunBacktest.mock.calls.length;

    // Navigate to Portfolios and edit the nested child portfolio (60/40 -> 50/50)
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    await user.click(screen.getByRole('button', { name: /edit trend sleeve/i }));

    const w1 = screen.getByLabelText('Weight 1');
    const w2 = screen.getByLabelText('Weight 2');
    await user.clear(w1);
    await user.type(w1, '50');
    await user.clear(w2);
    await user.type(w2, '50');
    await user.click(screen.getByRole('button', { name: /update portfolio/i }));

    // Parent blended backtest must automatically re-run with updated 50/50 child sleeve (80 VTI / 10 GLD / 10 SPY)
    await waitFor(() => {
      expect(mockedRunBacktest.mock.calls.length).toBeGreaterThan(callsBeforeEdit);
    });
    const lastReq = mockedRunBacktest.mock.calls[mockedRunBacktest.mock.calls.length - 1][0];
    expect(lastReq.portfolio.name).toBe('80/20 Blended');
    expect(computePortfolioLeafAllocations(lastReq.portfolio)).toEqual([
      { ticker: 'VTI', weight: 80 },
      { ticker: 'GLD', weight: 10 },
      { ticker: 'SPY', weight: 10 },
    ]);
  });

  it('shows only the URL portfolio (not unrelated localStorage portfolios) when loading a shared URL', async () => {
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-local-only',
          name: 'Local Only Mix',
          allocations: [{ ticker: 'QQQ', weight: 100 }],
          rebalance_threshold_pct: null,
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1,
        },
      ])
    );

    const urlToken = encodeCustomPortfolioParam({
      name: 'URL Portfolio',
      allocations: [
        { ticker: 'SPY', weight: 60 },
        { ticker: 'GLD', weight: 40 },
      ],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/backtest?data=${urlToken}`);

    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'URL Portfolio' })).toHaveAttribute(
        'aria-pressed',
        'true'
      );
    });
    expect(
      within(toggleGroup).queryByRole('button', { name: /local only mix/i })
    ).not.toBeInTheDocument();
  });

  it('blocks deleting a strategy while used by a portfolio, allows deleting once removed or unused, and never recreates deleted strategies on refresh', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-1',
          name: 'Balanced Mix',
          allocations: [
            { ticker: 'SPY', weight: 60 },
            { ticker: 'BND', weight: 40 },
          ],
          native_strategy_ids: ['strat-1'],
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1,
        },
      ])
    );
    window.localStorage.setItem(
      STRATEGIES_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'strat-1',
          spec: { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
          saved_at: 1,
        },
        {
          id: 'strat-2',
          spec: {
            kind: 'dca',
            name: 'DCA +$100 Weekly',
            direction: 'contribute',
            amount: 100,
            frequency: 'weekly',
          },
          saved_at: 2,
        },
      ])
    );

    const firstRender = render(<App />);
    await screen.findByRole('group', { name: /chart series toggles/i });
    expect(screen.getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(screen.queryByText(/\bRf:/i)).not.toBeInTheDocument();

    // Enable Balanced Mix with DCA +$100 Weekly overlay
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    await user.click(screen.getByRole('button', { name: 'DCA +$100 Weekly' }));
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Balanced Mix $100/week' })
      ).toBeInTheDocument();
    });

    // On Strategies page: Drift Band ±3% is used by Balanced Mix -> delete disabled; DCA is not on any portfolio -> delete enabled
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /strategies/i }));
    expect(screen.queryByRole('button', { name: /edit drift band ±3%/i })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /delete drift band ±3%/i })).toBeDisabled();

    const dcaDeleteBtn = screen.getByRole('button', { name: /delete dca \+\$100 weekly/i });
    expect(dcaDeleteBtn).toBeEnabled();
    await user.click(dcaDeleteBtn);
    expect(screen.queryByText('DCA +$100 Weekly')).not.toBeInTheDocument();

    // Page refresh keeps Balanced Mix $100/week running without recreating deleted DCA in Saved Strategies
    firstRender.unmount();
    render(<App />);
    const nav2 = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav2).getByRole('link', { name: /strategies/i }));
    expect(screen.queryByText('DCA +$100 Weekly')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /delete drift band ±3%/i })).toBeInTheDocument();

    await user.click(within(nav2).getByRole('link', { name: /backtest/i }));
    const toggleGroup2 = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(
      within(toggleGroup2).getByRole('button', { name: 'Balanced Mix $100/week' })
    ).toBeInTheDocument();
  });

  it('deduplicates legacy localStorage strategies on load and remaps portfolio native_strategy_ids to the surviving strategy', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      STRATEGIES_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'strat-1',
          spec: { kind: 'drift_band_rebalance', name: 'Drift Band ±3%', threshold_pct: 3 },
          saved_at: 1,
        },
        {
          id: 'strat-6',
          spec: { kind: 'drift_band_rebalance', name: 'Rebalance Drift ±3%', threshold_pct: 3 },
          saved_at: 2,
        },
      ])
    );
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-1',
          name: 'Razor Sharpe',
          allocations: [{ ticker: 'SPY', weight: 100 }],
          native_strategy_ids: ['strat-6'],
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1,
        },
      ])
    );
    window.history.replaceState(null, '', '/strategies?data=VT,SPY');

    render(<App />);

    // Only ONE "Drift Band ±3%" strategy card exists (and no Edit button)
    expect(screen.getByRole('heading', { name: /saved strategies \(1\)/i })).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /delete drift band ±3%/i })).toHaveLength(1);
    expect(screen.queryByRole('button', { name: /edit drift band ±3%/i })).not.toBeInTheDocument();

    // Persisted localStorage strategies are deduplicated and migrated to immutable Strategy values
    await waitFor(() => {
      const storedStrats = JSON.parse(
        window.localStorage.getItem(STRATEGIES_STORAGE_KEY) ?? '[]'
      );
      expect(storedStrats).toHaveLength(1);
      expect(storedStrats[0]).toEqual({
        kind: 'drift_band_rebalance',
        name: 'Drift Band ±3%',
        threshold_pct: 3,
      });

      const storedPortfolios = JSON.parse(
        window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
      );
      expect(storedPortfolios[0].id).toBeUndefined();
      expect(storedPortfolios[0].allocations).toBeUndefined();
      expect(storedPortfolios[0].strategies).toEqual([
        {
          kind: 'drift_band_rebalance',
          name: 'Drift Band ±3%',
          threshold_pct: 3,
        },
      ]);
    });

    // Navigating to Portfolios confirms Razor Sharpe still has Drift Band ±3% attached (card badge + picker chip)
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /portfolios/i }));
    expect(screen.getAllByText('Drift Band ±3%')).toHaveLength(2);
  });

  it('deduplicates existing identical portfolios on load and blocks creating a renamed duplicate unless built-in strategies differ', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      STRATEGIES_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'strat-rp',
          spec: {
            kind: 'risk_parity',
            name: 'Risk Parity 63d Weekly',
            vol_lookback_days: 63,
            check_frequency: 'weekly',
          },
          saved_at: 1,
        },
        {
          id: 'strat-trend',
          spec: {
            kind: 'trend_following',
            name: 'Trend 21/126d Weekly',
            fast_lookback_days: 21,
            slow_lookback_days: 126,
            check_frequency: 'weekly',
            cash_ticker: null,
          },
          saved_at: 2,
        },
      ])
    );
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        {
          id: 'saved-1',
          name: 'Trend Following',
          allocations: [
            { ticker: 'VTI', weight: 60 },
            { ticker: 'VXUS', weight: 20 },
            { ticker: 'BND', weight: 20 },
          ],
          native_strategy_ids: ['strat-rp'],
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 1,
        },
        {
          id: 'saved-2',
          name: 'Trend Following 2',
          allocations: [
            { ticker: 'VTI', weight: 60 },
            { ticker: 'VXUS', weight: 20 },
            { ticker: 'BND', weight: 20 },
          ],
          native_strategy_ids: ['strat-rp'],
          initial_capital: 10000,
          risk_free_rate_pct: 4.36,
          align_to_benchmarks: true,
          start_date: null,
          end_date: null,
          saved_at: 2,
        },
      ])
    );
    window.history.replaceState(null, '', '/portfolios?data=VT,SPY');

    render(<App />);

    // Existing identical "Trend Following 2" in localStorage is collapsed on load
    expect(screen.getByRole('heading', { name: /saved portfolios \(1\)/i })).toBeInTheDocument();
    expect(screen.queryByText('Trend Following 2')).not.toBeInTheDocument();

    // Trying to save "Trend Following 2" with identical default 60/20/20 allocations + same Risk Parity strategy errors
    await user.click(screen.getByRole('button', { name: /^create portfolio$/i }));
    await user.type(screen.getByLabelText(/portfolio name/i), 'Trend Following 2');
    const builtInGroup = screen.getByRole('group', { name: /built-in portfolio strategies/i });
    await user.click(within(builtInGroup).getByRole('button', { name: 'Risk Parity 63d Weekly' }));
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    expect(screen.getByRole('alert')).toHaveTextContent(
      /identical portfolio.*"Trend Following"/i
    );

    // Adding a different built-in strategy modifier makes "Trend Following 2" distinct and allowed
    await user.click(within(builtInGroup).getByRole('button', { name: 'Trend 21/126d Weekly' }));
    await user.click(screen.getByRole('button', { name: /save portfolio/i }));

    expect(screen.getByRole('heading', { name: /saved portfolios \(2\)/i })).toBeInTheDocument();
    expect(screen.getByText('Trend Following 2')).toBeInTheDocument();
  });

  it('shows Create Backtest to the left of Share Backtest Link in the header and opens the builder from any page', async () => {
    const user = userEvent.setup();
    window.history.replaceState(null, '', '/portfolios?data=VT,SPY');

    render(<App />);

    const header = screen.getByRole('banner');
    const createBtn = within(header).getByRole('button', { name: /^create backtest$/i });
    const shareBtn = within(header).getByRole('button', { name: /^share backtest link$/i });
    expect(createBtn).toBeInTheDocument();
    expect(shareBtn).toBeInTheDocument();
    expect(
      Boolean(createBtn.compareDocumentPosition(shareBtn) & Node.DOCUMENT_POSITION_FOLLOWING)
    ).toBe(true);

    // Clicking the header Create Backtest button from /portfolios switches to /backtest and expands the builder
    await user.click(createBtn);
    expect(window.location.pathname).toBe('/backtest');
    expect(await screen.findByRole('button', { name: /^test$/i })).toBeInTheDocument();
  });

  it('renders a Feedback? link in the left navigation pointing to the GitHub issues page', async () => {
    render(<App />);

    const nav = await screen.findByRole('navigation', { name: /main navigation/i });
    const feedbackLink = within(nav).getByRole('link', { name: /feedback\?/i });
    expect(feedbackLink).toHaveAttribute(
      'href',
      'https://github.com/jwineman/portfolio-backtester/issues'
    );
    expect(feedbackLink).toHaveAttribute('target', '_blank');
    expect(feedbackLink).toHaveAttribute('rel', expect.stringContaining('noopener'));
  });

  it('displays investor-focused header subtitle and crawlable capability footer with GitHub repo link', async () => {
    render(<App />);

    const header = await screen.findByRole('banner');
    expect(header).toHaveTextContent(
      /free daily portfolio backtester · full history · rebalancing, trend, risk parity & tax drag/i
    );

    const footer = screen.getByRole('contentinfo');
    expect(footer).toHaveTextContent(/no paywalls/i);
    expect(footer).toHaveTextContent(/after-tax drag/i);
    const repoLink = within(footer).getByRole('link', { name: /github/i });
    expect(repoLink).toHaveAttribute(
      'href',
      'https://github.com/jwineman/portfolio-backtester'
    );
  });

  it('prepopulates Slow & Steady, Risk Adjusted Growth, Basic Trend Following, and Blended 80/20 into localStorage when there is no ?d in the URL', async () => {
    window.history.replaceState(null, '', '/');

    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })
      ).toHaveAttribute('aria-pressed', 'true');
      expect(within(toggleGroup).queryByRole('button', { name: 'S&P 500' })).not.toBeInTheDocument();
      expect(
        within(toggleGroup).queryByRole('button', { name: /AOR|Nasdaq/i })
      ).not.toBeInTheDocument();
      expect(
        within(toggleGroup).getByRole('button', { name: 'Slow & Steady ±3% rebalance' })
      ).toHaveAttribute('aria-pressed', 'true');
      expect(
        within(toggleGroup).getByRole('button', { name: 'Risk Adjusted Growth ±3% rebalance' })
      ).toHaveAttribute('aria-pressed', 'true');
      expect(
        within(toggleGroup).getByRole('button', { name: 'Basic Trend Following' })
      ).toHaveAttribute('aria-pressed', 'true');
      expect(
        within(toggleGroup).getByRole('button', {
          name: 'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
        })
      ).toHaveAttribute('aria-pressed', 'true');
    });

    const storedPortfolios = JSON.parse(
      window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
    );
    expect(storedPortfolios.map((p: { name: string }) => p.name)).toEqual([
      'Slow & Steady',
      'Risk Adjusted Growth',
      'Blended 80/20 Risk Adj Growth / Basic Trend Foll',
      'Basic Trend Following',
    ]);

    const blended = storedPortfolios[2];
    expect(blended.slices).toHaveLength(2);
    expect(blended.slices[0]).toMatchObject({ kind: 'portfolio', weight: 80 });
    expect(blended.slices[0].portfolio.name).toBe('Risk Adjusted Growth');
    expect(blended.slices[1]).toMatchObject({ kind: 'portfolio', weight: 20 });
    expect(blended.slices[1].portfolio.name).toBe('Basic Trend Following');
    expect(blended.slices[1].portfolio.strategies.map((s: { name: string }) => s.name)).toEqual([
      'Trend 21/126d Weekly',
      'Risk Parity 63d Weekly',
    ]);
    expect(blended.strategies.map((s: { name: string }) => s.name)).toEqual(['Drift Band ±3%']);

    const basicTrend = storedPortfolios[3];
    expect(basicTrend.slices).toEqual([
      { kind: 'ticker', symbol: 'VT', weight: 60 },
      { kind: 'ticker', symbol: 'GLDM', weight: 30 },
      { kind: 'ticker', symbol: 'IBIT', weight: 10 },
    ]);
    expect(basicTrend.strategies.map((s: { name: string }) => s.name)).toEqual([
      'Trend 21/126d Weekly',
      'Vol Target 15% 63d Weekly Breadth',
      'Risk Parity 63d Weekly',
    ]);

    const storedStrategies = JSON.parse(
      window.localStorage.getItem(STRATEGIES_STORAGE_KEY) ?? '[]'
    );
    expect(storedStrategies.map((s: { name: string }) => s.name)).toEqual([
      'Drift Band ±3%',
      'Trend 21/126d Weekly',
      'Risk Parity 63d Weekly',
      'Vol Target 15% 63d Weekly Breadth',
      'DCA +$100 Weekly',
    ]);

    // Synced URL carries all 4 starter backtests and selects the 4th (Basic Trend Following) by default
    await waitFor(() => {
      const synced = parseChartUrlState(window.location.search);
      expect(synced.portfolios).toHaveLength(4);
      expect(synced.selectedSeries).toEqual({ kind: 'custom', index: 3 });
    });
  });

  it('does not overwrite or evict saved localStorage portfolios and strategies when opening a crafted share URL', async () => {
    const savedPortfolios = Array.from({ length: 12 }, (_, i) => ({
      name: `Victim Portfolio ${i + 1}`,
      slices: [
        { kind: 'ticker', symbol: 'SPY', weight: 50 + i },
        { kind: 'ticker', symbol: 'TLT', weight: 50 - i },
      ],
      strategies: [],
    }));
    const savedStrategies = Array.from({ length: 20 }, (_, i) => {
      const pct = 1 + i * 0.5;
      return {
        kind: 'drift_band_rebalance',
        name: `Drift Band ±${pct}%`,
        threshold_pct: pct,
      };
    });
    window.localStorage.setItem(PORTFOLIOS_STORAGE_KEY, JSON.stringify(savedPortfolios));
    window.localStorage.setItem(STRATEGIES_STORAGE_KEY, JSON.stringify(savedStrategies));

    // Craft a share link with 1 root portfolio + 11 distinct non-inline sub-portfolios + 20 strategies
    const subSlices = Array.from({ length: 11 }, (_, i) => ({
      kind: 'portfolio' as const,
      weight: i === 0 ? 10 : 9,
      portfolio: {
        name: `Attacker Sub ${i + 1}`,
        slices: [
          { kind: 'ticker' as const, symbol: 'QQQ', weight: 60 + i },
          { kind: 'ticker' as const, symbol: 'GLD', weight: 40 - i },
        ],
        strategies: [
          {
            kind: 'drift_band_rebalance' as const,
            name: `Attacker Native ${i + 1}`,
            threshold_pct: 11 + i,
          },
        ],
      },
    }));
    const overlayStrategies = Array.from({ length: 9 }, (_, i) => ({
      kind: 'drift_band_rebalance' as const,
      name: `Attacker Overlay ${i + 1}`,
      threshold_pct: 31 + i,
    }));
    const craftedToken = encodeCustomPortfolioParam({
      name: 'Attacker Root',
      allocations: [{ ticker: 'QQQ', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
      portfolio: {
        name: 'Attacker Root',
        slices: subSlices,
        strategies: [],
      },
      overlay_strategies: overlayStrategies,
    });

    window.history.replaceState(null, '', `/backtest?data=VT,${craftedToken}`);
    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(within(toggleGroup).getByRole('button', { name: /^attacker root/i })).toBeInTheDocument();

    // Victim's saved portfolios and strategies in localStorage must remain completely intact.
    const afterPortfolios = JSON.parse(
      window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY) ?? '[]'
    );
    const afterStrategies = JSON.parse(
      window.localStorage.getItem(STRATEGIES_STORAGE_KEY) ?? '[]'
    );
    expect(afterPortfolios.map((p: { name: string }) => p.name)).toEqual(
      savedPortfolios.map((p) => p.name)
    );
    expect(afterStrategies.map((s: { name: string }) => s.name)).toEqual(
      savedStrategies.map((s) => s.name)
    );
  });

  it('places Rebalance Event Log directly below the growth graph and links event clicks and strategy filters to chart markers', async () => {
    const user = userEvent.setup();
    mockedRunBacktest.mockImplementation(async (req): Promise<BacktestResponse> => {
      const base = makeResponseFor(req);
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          strategies: ['Drift Band ±3%', 'Trend 21/126d Weekly'],
          rebalance_count: 2,
          strategy_telemetry: [
            {
              date: '2024-01-02',
              gross_exposure_pct: 100,
              trend_exposure: 1.0,
              ticker_trend_exposure: { VTI: 1.0, BND: 1.0 },
              weights: { VTI: 60, BND: 40 },
            },
            {
              date: '2024-01-04',
              gross_exposure_pct: 40,
              trend_exposure: 0.4,
              ticker_trend_exposure: { VTI: 0.0, BND: 1.0 },
              weights: { BND: 40, CASH: 60 },
            },
          ],
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10400,
              triggers: [{ kind: 'drift_band', ticker: 'VTI', drift_pct: 3.4 }],
              weights_before: { VTI: 63.4, BND: 36.6 },
              weights_after: { VTI: 60, BND: 40 },
            },
            {
              date: '2024-01-04',
              portfolio_value: 10200,
              triggers: [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }],
              weights_before: { VTI: 60, BND: 40 },
              weights_after: { VTI: 0, BND: 40, CASH: 60 },
            },
          ],
        },
      };
    });

    render(<App />);
    await screen.findByRole('group', { name: /chart series toggles/i });

    // Run a quick backtest so a portfolio with rebalance events is selected
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    // Backtest view defaults to the "Chart" tab, rendered inside the Growth of $10,000 section
    const growthSection = document.getElementById('growth-chart-section');
    expect(growthSection).not.toBeNull();
    const tablist = within(growthSection!).getByRole('tablist', { name: /backtest view/i });
    const chartTab = within(tablist).getByRole('tab', { name: /^chart$/i });
    const dataTab = within(tablist).getByRole('tab', { name: /^data$/i });
    expect(chartTab).toHaveAttribute('aria-selected', 'true');
    expect(dataTab).toHaveAttribute('aria-selected', 'false');

    // 4 KPI boxes sit inside the Chart/Data section, below the selector/toggle and above Growth of $10,000
    const kpiOnChart = within(growthSection!).getByText('Dividend Yield');
    const growthHeading = within(growthSection!).getByRole('heading', {
      name: /growth of \$10,000/i,
    });
    expect(
      tablist.compareDocumentPosition(kpiOnChart) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      kpiOnChart.compareDocumentPosition(growthHeading) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    // Chart tab shows: Growth of $10,000 -> Exposure & Allocation (disabled with explanation when neither Vol Targeting nor Risk Parity applies) -> collapsed Drawdown Chart -> Rebalance Event Log
    const logSection = await screen.findByRole('region', { name: /rebalance event log/i });
    const exposureToggle = within(growthSection!).getByRole('button', {
      name: /exposure & allocation/i,
    });
    expect(exposureToggle).toBeDisabled();
    expect(exposureToggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      within(growthSection!).getByText(/requires volatility targeting, leverage, or risk parity/i)
    ).toBeInTheDocument();
    const drawdownToggle = within(growthSection!).getByRole('button', {
      name: /drawdown \(underwater curve\)/i,
    });
    expect(drawdownToggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      growthHeading.compareDocumentPosition(exposureToggle) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      exposureToggle.compareDocumentPosition(drawdownToggle) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      drawdownToggle.compareDocumentPosition(logSection) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(growthSection).not.toBeNull();
    const rangeGroup = within(growthSection!).getByRole('group', { name: /chart date range/i });
    expect(within(rangeGroup).getByText(/3 trading days \(0\.01 yrs\)/i)).toBeInTheDocument();
    expect(within(growthSection!).queryByText('2024-01-02 → 2024-01-04')).not.toBeInTheDocument();
    expect(within(growthSection!).getByText(/youngest ticker:/i)).toBeInTheDocument();
    expect(within(growthSection!).getByText(/risk-free rate:/i)).toBeInTheDocument();
    expect(within(growthSection!).getByText(/earliest price history sets the backtest start/i)).toBeInTheDocument();
    expect(
      growthSection!.compareDocumentPosition(logSection) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    // Data tab content is not shown while on Chart tab
    expect(
      screen.queryByRole('heading', { name: /performance vs\. benchmarks/i })
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('region', { name: /tax estimate/i })).not.toBeInTheDocument();

    // Strategy filter starts on All by default so both events are visible immediately
    const initialFilterGroup = within(growthSection!).getByRole('group', {
      name: /filter rebalance events by strategy/i,
    });
    expect(within(initialFilterGroup).getByRole('button', { name: /^all \(/i })).toHaveAttribute(
      'aria-pressed',
      'true'
    );
    expect(
      within(initialFilterGroup).getByRole('button', { name: /trend 21\/126d weekly/i })
    ).toHaveAttribute('aria-pressed', 'false');

    // Rebalance Event Log starts expanded by default — clicking multiple event rows pins ALL of them on the growth graph at once
    await user.click(within(logSection).getByRole('button', { name: /2024-01-04/i }));
    await user.click(within(logSection).getByRole('button', { name: /2024-01-03/i }));
    const chartMarkers = within(growthSection!).getByRole('region', {
      name: /active chart rebalance markers/i,
    });
    expect(chartMarkers).toHaveTextContent('2024-01-04');
    expect(chartMarkers).toHaveTextContent('2024-01-03');
    expect(chartMarkers).toHaveTextContent('Trend 21/126d Weekly');
    expect(
      within(chartMarkers).getByRole('button', { name: /clear all pinned rebalances/i })
    ).toBeInTheDocument();

    // Strategy filter pills live inside the growth graph (not inside Rebalance Event Log)
    // and filter both the chart overlay and the log table below
    expect(
      within(logSection).queryByRole('group', { name: /filter rebalance events by strategy/i })
    ).not.toBeInTheDocument();
    const filterGroup = within(growthSection!).getByRole('group', {
      name: /filter rebalance events by strategy/i,
    });
    await user.click(within(filterGroup).getByRole('button', { name: /drift band ±3%/i }));
    expect(within(logSection).getByText('2024-01-03')).toBeInTheDocument();
    expect(within(logSection).queryByText('2024-01-04')).not.toBeInTheDocument();
    expect(chartMarkers).toHaveTextContent(/drift band ±3%/i);
    expect(chartMarkers).toHaveTextContent(/1 event/i);

    // Clearing strategy overlay from the chart also resets the filter in the log
    await user.click(within(growthSection!).getByRole('button', { name: /clear strategy overlay/i }));
    expect(within(logSection).getByText('2024-01-04')).toBeInTheDocument();

    // Switching to "Data" tab keeps the same tab bar mounted and shows: 4 KPI boxes -> Performance vs. Benchmarks -> Tax Estimate
    await user.click(dataTab);
    expect(dataTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByRole('heading', { name: /growth of \$10,000/i })).not.toBeInTheDocument();
    const kpiHeading = screen.getAllByText('Dividend Yield')[0];
    const metricsHeading = screen.getByRole('heading', { name: /performance vs\. benchmarks/i });
    const taxSection = screen.getByRole('region', { name: /tax estimate/i });
    expect(
      kpiHeading.compareDocumentPosition(metricsHeading) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      metricsHeading.compareDocumentPosition(taxSection) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
  });

  it('links Chart and Data tabs to /backtest/chart and /backtest/data on direct load, tab click, and popstate', async () => {
    const user = userEvent.setup();
    window.history.replaceState(null, '', '/backtest/data?data=VT,SPY');

    render(<App />);

    // Direct load to /backtest/data opens directly on the Data tab
    const dataTab = await screen.findByRole('tab', { name: /^data$/i });
    const chartTab = screen.getByRole('tab', { name: /^chart$/i });
    expect(dataTab).toHaveAttribute('aria-selected', 'true');
    expect(chartTab).toHaveAttribute('href', expect.stringMatching(/^\/backtest\/chart(\?|$)/));
    expect(dataTab).toHaveAttribute('href', expect.stringMatching(/^\/backtest\/data(\?|$)/));
    expect(
      screen.getByRole('heading', { name: /performance vs\. benchmarks/i })
    ).toBeInTheDocument();

    // Clicking Chart tab updates URL to /backtest/chart while keeping query params
    await user.click(chartTab);
    expect(window.location.pathname).toBe('/backtest/chart');
    expect(chartTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('heading', { name: /growth of \$10,000/i })).toBeInTheDocument();

    // Clicking Data tab updates URL back to /backtest/data
    await user.click(dataTab);
    expect(window.location.pathname).toBe('/backtest/data');
    expect(dataTab).toHaveAttribute('aria-selected', 'true');

    // Browser Back/Forward (popstate) syncs the active tab with the pathname
    window.history.replaceState(null, '', `/backtest/chart${window.location.search}`);
    window.dispatchEvent(new PopStateEvent('popstate'));
    await waitFor(() => {
      expect(chartTab).toHaveAttribute('aria-selected', 'true');
    });
  });

  it('provides a backtest selector synced with Rebalance Event Log, Data tab, and enabling backtest pills on the graph', async () => {
    const user = userEvent.setup();
    mockedRunBacktest.mockImplementation(async (req): Promise<BacktestResponse> => {
      const base = makeResponseFor(req);
      const name = req.portfolio?.name ?? '';
      if (name === 'Alpha Trend') {
        return {
          ...base,
          portfolio: {
            ...base.portfolio,
            label: 'Alpha Trend',
            strategies: ['Trend 21/126d Weekly'],
            metrics: makeMetrics({ sharpe_ratio: 1.8, cagr: 0.14 }),
            rebalance_count: 1,
            rebalance_events: [
              {
                date: '2024-01-04',
                portfolio_value: 10800,
                triggers: [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }],
                weights_before: { QQQ: 100 },
                weights_after: { QQQ: 0, CASH: 100 },
                realized_gains: {
                  fifo: { short_term: 1000, long_term: 0 },
                  hifo: { short_term: 500, long_term: 0 },
                },
              },
            ],
            realized_gains: [
              {
                date: '2024-01-04',
                fifo: { short_term: 1000, long_term: 0 },
                hifo: { short_term: 500, long_term: 0 },
              },
            ],
          },
        };
      }
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          label: 'Beta Drift',
          strategies: ['Drift Band ±3%'],
          metrics: makeMetrics({ sharpe_ratio: 1.1, cagr: 0.09 }),
          rebalance_count: 1,
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10300,
              triggers: [{ kind: 'drift_band', ticker: 'TLT', drift_pct: 3.5 }],
              weights_before: { TLT: 103.5 },
              weights_after: { TLT: 100 },
              realized_gains: {
                fifo: { short_term: 0, long_term: 2000 },
                hifo: { short_term: 0, long_term: 2000 },
              },
            },
          ],
          realized_gains: [
            {
              date: '2024-01-03',
              fifo: { short_term: 0, long_term: 2000 },
              hifo: { short_term: 0, long_term: 2000 },
            },
          ],
        },
      };
    });

    const tokenA = encodeCustomPortfolioParam({
      name: 'Alpha Trend',
      allocations: [{ ticker: 'QQQ', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    const tokenB = encodeCustomPortfolioParam({
      name: 'Beta Drift',
      allocations: [{ ticker: 'TLT', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/backtest/chart?data=${tokenA},${tokenB},VT`);

    render(<App />);

    const growthSection = await waitFor(() => {
      const el = document.getElementById('growth-chart-section');
      expect(el).not.toBeNull();
      return el!;
    });

    // Selector defaults to highest-Sharpe visible backtest (Alpha Trend)
    const selector = await within(growthSection).findByLabelText(/selected backtest/i);
    await waitFor(() => {
      expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
        'Alpha Trend'
      );
    });
    const betaOption = within(selector).getByRole('option', {
      name: 'Beta Drift',
    }) as HTMLOptionElement;

    // Selecting Beta Drift from the dropdown updates Rebalance Event Log and Data tab (KPIs + Tax Estimate)
    await user.selectOptions(selector, betaOption.value);
    const logSection = screen.getByRole('region', { name: /rebalance event log/i });
    expect(logSection).toHaveTextContent('Beta Drift');
    expect(logSection).toHaveTextContent('2024-01-03');

    await user.click(screen.getByRole('tab', { name: /^data$/i }));
    expect(screen.getByRole('heading', { name: 'Beta Drift' })).toBeInTheDocument();
    // Beta Drift FIFO tax: 2000 LT * 15% = $300
    expect(screen.getByRole('region', { name: /tax estimate/i })).toHaveTextContent('Est. Tax: $300');

    // Switch back to Chart: disabling then re-enabling Alpha Trend on the graph makes Alpha Trend the selected backtest
    await user.click(screen.getByRole('tab', { name: /^chart$/i }));
    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    const alphaToggle = within(toggleGroup).getByRole('button', { name: 'Alpha Trend' });
    await user.click(alphaToggle); // hide Alpha Trend (Beta Drift remains selected)
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      'Beta Drift'
    );

    await user.click(alphaToggle); // enable Alpha Trend -> updates selected backtest to Alpha Trend!
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      'Alpha Trend'
    );
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      '2024-01-04'
    );

    // Disabling then re-enabling Global Stock Market (a benchmark pill) does NOT steal focus from Alpha Trend
    const vtToggle = within(toggleGroup).getByRole('button', { name: 'Global Stock Market' });
    await user.click(vtToggle); // disable Global Stock Market
    await user.click(vtToggle); // re-enable Global Stock Market -> Alpha Trend remains selected
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      'Alpha Trend'
    );
    expect((selector as HTMLSelectElement).value).not.toBe('VT');

    // Explicitly selecting Global Stock Market from the dropdown still selects VT and persists it in ?d=
    await user.selectOptions(selector, 'VT');
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      'Global Stock Market'
    );
    expect((selector as HTMLSelectElement).value).toBe('VT');

    // Persists the explicitly selected series in ?d= so reloading restores it instead of highest Sharpe (Alpha Trend)
    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).selectedSeries).toEqual({
        kind: 'benchmark',
        ticker: 'VT',
      });
    });

    // Now select the lower-Sharpe custom backtest (Beta Drift) and verify reload restores Beta Drift
    await user.selectOptions(selector, betaOption.value);
    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).selectedSeries).toEqual({
        kind: 'custom',
        index: 1,
      });
    });
    const persistedSearch = window.location.search;
    cleanup();

    window.history.replaceState(null, '', `/backtest/chart${persistedSearch}`);
    render(<App />);
    await waitFor(() => {
      expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
        'Beta Drift'
      );
    });
  });

  it('prefers visible portfolio backtests over higher-Sharpe benchmarks in default focus so strategy filters stay visible', async () => {
    const user = userEvent.setup();
    mockedRunBacktest.mockImplementation(async (req): Promise<BacktestResponse> => {
      const base = makeResponseFor(req);
      const name = req.portfolio?.name ?? '';
      if (name !== 'Crypto Drift') {
        return {
          ...base,
          portfolio: {
            ...base.portfolio,
            label: 'Global Stock Market',
            metrics: makeMetrics({ sharpe_ratio: 2.5, cagr: 0.2 }),
          },
        };
      }
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          label: 'Crypto Drift',
          strategies: ['Drift Band ±15%'],
          metrics: makeMetrics({ sharpe_ratio: 0.4, cagr: 0.05 }),
          rebalance_count: 1,
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10200,
              triggers: [{ kind: 'drift_band', ticker: 'BTC-USD', drift_pct: 16.0 }],
              weights_before: { 'BTC-USD': 66, 'ETH-USD': 34 },
              weights_after: { 'BTC-USD': 50, 'ETH-USD': 50 },
            },
          ],
        },
      };
    });

    const token = encodeCustomPortfolioParam({
      name: 'Crypto Drift',
      allocations: [
        { ticker: 'BTC-USD', weight: 50 },
        { ticker: 'ETH-USD', weight: 50 },
      ],
      rebalance_threshold_pct: 15,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/backtest/chart?data=${token},VT`);

    render(<App />);

    // Even though VT has Sharpe 2.5 vs Crypto Drift's 0.4, default focus picks the portfolio backtest
    await waitFor(() => {
      expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
        'Crypto Drift'
      );
    });
    const growthSection = document.getElementById('growth-chart-section')!;
    expect(within(growthSection).getByRole('button', { name: /drift band ±15%/i })).toBeInTheDocument();

    // Hiding the only visible portfolio falls back cleanly to the remaining benchmark (Global Stock Market)
    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    await user.click(within(toggleGroup).getByRole('button', { name: /^crypto drift/i }));
    expect(screen.getByRole('region', { name: /rebalance event log/i })).toHaveTextContent(
      'Global Stock Market'
    );
  });

  it('shows Exposure & Allocation collapsed by default inside the chart card and omits Vol Target / Risk Parity from strategy filter pills', async () => {
    const user = userEvent.setup();
    mockedRunBacktest.mockImplementation(async (req): Promise<BacktestResponse> => {
      const base = makeResponseFor(req);
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          strategies: ['Risk Parity 63d Weekly', 'Vol Target 15% 63d 2x Weekly Breadth'],
          rebalance_count: 2,
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10500,
              triggers: [{ kind: 'signal', strategy: 'Vol Target 15% 63d 2x Weekly Breadth' }],
              weights_before: { VT: 60, GLDM: 40 },
              weights_after: { VT: 84, GLDM: 56 },
              trades: [
                { ticker: 'VT', side: 'buy', shares: 24, dollar_amount: 2400, price: 100 },
              ],
            },
            {
              date: '2024-01-04',
              portfolio_value: 10600,
              triggers: [{ kind: 'signal', strategy: 'Risk Parity 63d Weekly' }],
              weights_before: { VT: 84, GLDM: 56 },
              weights_after: { VT: 70, GLDM: 70 },
              trades: [
                { ticker: 'GLDM', side: 'buy', shares: 14, dollar_amount: 1400, price: 100 },
              ],
            },
          ],
          strategy_telemetry: [
            {
              date: '2024-01-02',
              gross_exposure_pct: 100,
              trend_exposure: 1,
              ticker_trend_exposure: { VT: 1, GLDM: 1 },
              weights: { VT: 60, GLDM: 40 },
            },
            {
              date: '2024-01-03',
              gross_exposure_pct: 140,
              trend_exposure: 1,
              ticker_trend_exposure: { VT: 1, GLDM: 1 },
              weights: { VT: 84, GLDM: 56 },
            },
          ],
        },
      };
    });

    const token = encodeCustomPortfolioParam({
      name: 'Vol Target Mix',
      allocations: [
        { ticker: 'VT', weight: 60 },
        { ticker: 'GLDM', weight: 40 },
      ],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/backtest/chart?data=${token}`);

    render(<App />);

    const growthSection = await waitFor(() => {
      const el = document.getElementById('growth-chart-section');
      expect(el).not.toBeNull();
      return el!;
    });

    // Exposure & Allocation renders right inside the growth chart card, collapsed by default,
    // with the Drawdown box directly below it (and above Rebalance Event Log)
    const exposureToggle = await within(growthSection).findByRole('button', {
      name: /exposure & allocation/i,
    });
    const drawdownToggle = within(growthSection).getByRole('button', {
      name: /drawdown \(underwater curve\)/i,
    });
    expect(exposureToggle).toHaveAttribute('aria-expanded', 'false');
    expect(drawdownToggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      exposureToggle.compareDocumentPosition(drawdownToggle) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(within(growthSection).queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();

    // Vol Target and Risk Parity toggles are omitted from strategy filter pills on both graph and log
    const logSection = screen.getByRole('region', { name: /rebalance event log/i });
    expect(
      drawdownToggle.compareDocumentPosition(logSection) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      within(growthSection).queryByRole('group', { name: /filter rebalance events by strategy/i })
    ).not.toBeInTheDocument();
    expect(
      within(logSection).queryByRole('group', { name: /filter rebalance events by strategy/i })
    ).not.toBeInTheDocument();

    // Expanding Exposure & Allocation shows both leverage and weights charts; collapsing hides them
    await user.click(exposureToggle);
    expect(exposureToggle).toHaveAttribute('aria-expanded', 'true');
    expect(within(growthSection).getByText(/gross exposure & leverage/i)).toBeInTheDocument();
    expect(within(growthSection).getByText(/portfolio weights over time/i)).toBeInTheDocument();

    await user.click(exposureToggle);
    expect(exposureToggle).toHaveAttribute('aria-expanded', 'false');
    expect(within(growthSection).queryByText(/gross exposure & leverage/i)).not.toBeInTheDocument();
  });

  it('requires a benchmark ticker, replaces the active benchmark on submit, and updates all 4 KPI cards to compare against it', async () => {
    const user = userEvent.setup();
    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })).toBeInTheDocument();
    // Benchmark cannot be removed from the graph via an × button (only toggled or replaced)
    expect(
      within(toggleGroup).queryByRole('button', { name: /remove benchmark/i })
    ).not.toBeInTheDocument();

    // Open Create Backtest: clearing Benchmark Ticker disables Test
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    const benchInput = screen.getByLabelText(/^benchmark ticker/i);
    expect(benchInput).toHaveValue('VT');
    await user.clear(benchInput);
    expect(screen.getByRole('button', { name: /^test$/i })).toBeDisabled();

    // Enter custom ticker VTI and run Test -> VTI replaces Global Stock Market on chart and in all 4 KPI boxes
    await user.type(benchInput, 'vti');
    expect(benchInput).toHaveValue('VTI');
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'VTI' })).toHaveAttribute(
        'aria-pressed',
        'true'
      );
      expect(within(toggleGroup).getByRole('button', { name: 'Bogle 3-Fund' })).toHaveAttribute(
        'aria-pressed',
        'true'
      );
    });
    expect(
      within(toggleGroup).queryByRole('button', { name: 'Global Stock Market' })
    ).not.toBeInTheDocument();
    expect(parseChartUrlState(window.location.search).benchmarkTicker).toBe('VTI');

    // All 4 KPI boxes compare the selected strategy (Bogle 3-Fund) against VTI
    const growthSection = document.getElementById('growth-chart-section')!;
    expect(within(growthSection).getByText(/vs VTI$/i)).toBeInTheDocument();
    expect(within(growthSection).getAllByText(/^vs VTI /i)).toHaveLength(4);
  });

  it('defaults Benchmark Ticker to VT even on a no-benchmark URL and adds VT to the graph on submit', async () => {
    const user = userEvent.setup();
    const urlToken = encodeCustomPortfolioParam({
      name: 'No Bench Mix',
      allocations: [{ ticker: 'SPY', weight: 100 }],
      rebalance_threshold_pct: null,
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    });
    window.history.replaceState(null, '', `/backtest/chart?data=${urlToken}`);

    render(<App />);

    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });
    // Even on a custom-only shared URL, VT is loaded (dimmed on chart) so the 4 KPI boxes compare against VT
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })
      ).toHaveAttribute('aria-pressed', 'false');
    });
    const growthSection = document.getElementById('growth-chart-section')!;
    expect(within(growthSection).getAllByText(/^vs VT /i)).toHaveLength(4);

    // Open Create Backtest: Benchmark Ticker is pre-filled with "VT", and submitting unhides VT on the graph
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    const benchInput = screen.getByLabelText(/^benchmark ticker/i);
    expect(benchInput).toHaveValue('VT');

    await user.click(screen.getByRole('button', { name: /^test$/i }));
    await waitFor(() => {
      expect(
        within(toggleGroup).getByRole('button', { name: 'Global Stock Market' })
      ).toHaveAttribute('aria-pressed', 'true');
    });
  });

  it('shows all unique benchmarks across enabled backtests without duplicates, syncs KPI boxes to each backtest benchmark, and hides benchmarks of disabled backtests', async () => {
    const user = userEvent.setup();
    window.localStorage.setItem(
      PORTFOLIOS_STORAGE_KEY,
      JSON.stringify([
        { name: 'Alpha Core', slices: [{ kind: 'ticker', symbol: 'VTI', weight: 100 }] },
        { name: 'Beta Growth', slices: [{ kind: 'ticker', symbol: 'QQQ', weight: 100 }] },
        { name: 'Gamma Income', slices: [{ kind: 'ticker', symbol: 'SCHD', weight: 100 }] },
      ])
    );

    render(<App />);
    const toggleGroup = await screen.findByRole('group', { name: /chart series toggles/i });

    // 1. Run Alpha Core with benchmark VTI
    await user.click(screen.getByRole('button', { name: /^create backtest$/i }));
    const portfoliosGroup = screen.getByRole('group', { name: /saved portfolios/i });
    const benchInput = screen.getByLabelText(/^benchmark ticker/i);
    await user.click(within(portfoliosGroup).getByRole('button', { name: /^alpha core/i }));
    await user.clear(benchInput);
    await user.type(benchInput, 'VTI');
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'Alpha Core' })).toBeInTheDocument();
      expect(within(toggleGroup).getByRole('button', { name: 'VTI' })).toBeInTheDocument();
    });

    // 2. Run Beta Growth with benchmark SPY -> BOTH VTI and S&P 500 appear as options
    await user.click(within(portfoliosGroup).getByRole('button', { name: /^beta growth/i }));
    await user.clear(benchInput);
    await user.type(benchInput, 'SPY');
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'Beta Growth' })).toBeInTheDocument();
      expect(within(toggleGroup).getByRole('button', { name: 'VTI' })).toBeInTheDocument();
      expect(within(toggleGroup).getByRole('button', { name: 'S&P 500' })).toBeInTheDocument();
    });

    // Selecting Beta Growth compares KPI boxes vs SPY; selecting Alpha Core compares vs VTI
    const growthSection = document.getElementById('growth-chart-section')!;
    expect(within(growthSection).getAllByText(/^vs SPY /i)).toHaveLength(4);
    const selector = within(growthSection).getByLabelText(/selected backtest/i);
    const alphaOpt = within(selector).getByRole('option', {
      name: 'Alpha Core',
    }) as HTMLOptionElement;
    await user.selectOptions(selector, alphaOpt.value);
    expect(within(growthSection).getAllByText(/^vs VTI /i)).toHaveLength(4);

    // 3. Run Gamma Income with benchmark VTI (same as Alpha Core) -> VTI still appears ONLY ONCE
    await user.click(within(portfoliosGroup).getByRole('button', { name: /^gamma income/i }));
    await user.clear(benchInput);
    await user.type(benchInput, 'VTI');
    await user.click(screen.getByRole('button', { name: /^test$/i }));

    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'Gamma Income' })).toBeInTheDocument();
    });
    expect(within(toggleGroup).getAllByRole('button', { name: 'VTI' })).toHaveLength(1);
    expect(within(toggleGroup).getAllByRole('button', { name: 'S&P 500' })).toHaveLength(1);
    expect(within(selector).getAllByRole('option', { name: 'VTI' })).toHaveLength(1);
    expect(within(selector).getAllByRole('option', { name: 'S&P 500' })).toHaveLength(1);

    // 4. Disabling Beta Growth hides S&P 500 from benchmark options; re-enabling restores it
    await user.click(within(toggleGroup).getByRole('button', { name: 'Beta Growth' }));
    await waitFor(() => {
      expect(
        within(toggleGroup).queryByRole('button', { name: 'S&P 500' })
      ).not.toBeInTheDocument();
    });
    expect(within(toggleGroup).getAllByRole('button', { name: 'VTI' })).toHaveLength(1);

    await user.click(within(toggleGroup).getByRole('button', { name: 'Beta Growth' }));
    await waitFor(() => {
      expect(within(toggleGroup).getByRole('button', { name: 'S&P 500' })).toBeInTheDocument();
    });
  });

  it('keeps the strategy filter on All by default on page load and persists it to ?d= only after the user enables it', async () => {
    const user = userEvent.setup();
    window.history.replaceState(null, '', '/');

    mockedRunBacktest.mockImplementation(async (req) => {
      const base = makeResponseFor(req);
      const hasTrend =
        (req.portfolio.strategies ?? []).some((s) => s.kind === 'trend_following') ||
        req.portfolio.slices.some(
          (sl) =>
            sl.kind === 'portfolio' &&
            (sl.portfolio.strategies ?? []).some((s) => s.kind === 'trend_following')
        );
      if (!hasTrend) return base;
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          strategies: ['Trend 21/126d Weekly'],
          rebalance_count: 2,
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10400,
              triggers: [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }],
              weights_before: { VT: 60, GLDM: 30, IBIT: 10 },
              weights_after: { VT: 60, GLDM: 30, IBIT: 10 },
            },
            {
              date: '2024-01-04',
              portfolio_value: 10200,
              triggers: [{ kind: 'drift_band', ticker: 'VT', drift_pct: 3.4 }],
              weights_before: { VT: 63.4, GLDM: 26.6, IBIT: 10 },
              weights_after: { VT: 60, GLDM: 30, IBIT: 10 },
            },
          ],
          strategy_telemetry: [
            {
              date: '2024-01-02',
              gross_exposure_pct: 100,
              trend_exposure: 1,
              ticker_trend_exposure: { VT: 1, GLDM: 1, IBIT: 1 },
            },
            {
              date: '2024-01-03',
              gross_exposure_pct: 50,
              trend_exposure: 0.5,
              ticker_trend_exposure: { VT: 1, GLDM: 0.5, IBIT: 0 },
            },
            {
              date: '2024-01-04',
              gross_exposure_pct: 50,
              trend_exposure: 0.5,
              ticker_trend_exposure: { VT: 1, GLDM: 0.5, IBIT: 0 },
            },
          ],
        },
      };
    });

    render(<App />);

    // Default selected starter is Basic Trend Following, which has Trend 21/126d Weekly
    const growthSection = await waitFor(() => {
      const el = document.getElementById('growth-chart-section');
      expect(el).not.toBeNull();
      return el!;
    });

    const trendBtn = await within(growthSection).findByRole('button', {
      name: /^Trend 21\/126d Weekly/i,
    });
    const allBtn = within(growthSection).getByRole('button', { name: /^All \(/i });

    // On initial page load without ?d= strategy filter, All is selected and Trend is NOT enabled
    expect(allBtn).toHaveAttribute('aria-pressed', 'true');
    expect(trendBtn).toHaveAttribute('aria-pressed', 'false');
    expect(parseChartUrlState(window.location.search).strategyFilter).toBeNull();

    // Trend shading switcher stays disabled until the user enables the Trend strategy filter
    const shadingGroup = within(growthSection).getByRole('group', {
      name: /trend shading asset selector/i,
    });
    expect(within(shadingGroup).getByRole('button', { name: 'Portfolio' })).toBeDisabled();

    // User clicks the Trend strategy filter pill -> enables shading and persists to ?d=
    await user.click(trendBtn);
    expect(trendBtn).toHaveAttribute('aria-pressed', 'true');
    expect(allBtn).toHaveAttribute('aria-pressed', 'false');
    expect(within(shadingGroup).getByRole('button', { name: 'Portfolio' })).toBeEnabled();
    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).strategyFilter).toBe(
        'Trend 21/126d Weekly'
      );
    });

    // Clicking All turns off the trend filter and clears it from ?d=
    await user.click(allBtn);
    expect(allBtn).toHaveAttribute('aria-pressed', 'true');
    expect(trendBtn).toHaveAttribute('aria-pressed', 'false');
    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).strategyFilter).toBeNull();
    });
  });

  it('enables the trend strategy filter on load when present in ?d= and clears it when switching portfolios', async () => {
    const user = userEvent.setup();
    const trendBacktest: Backtest = {
      portfolio: {
        name: 'Trend Core',
        slices: [
          { kind: 'ticker', symbol: 'VT', weight: 60 },
          { kind: 'ticker', symbol: 'GLDM', weight: 40 },
        ],
        strategies: [
          {
            kind: 'trend_following',
            name: 'Trend 21/126d Weekly',
            fast_lookback_days: 21,
            slow_lookback_days: 126,
            check_frequency: 'weekly',
            cash_ticker: null,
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
    const plainBacktest: Backtest = {
      portfolio: {
        name: 'Plain 60/40',
        slices: [
          { kind: 'ticker', symbol: 'VT', weight: 60 },
          { kind: 'ticker', symbol: 'BND', weight: 40 },
        ],
      },
      overlay_strategies: [],
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const params = buildChartSearchParams(
      ['VT'],
      { VT: false },
      'linear',
      true,
      undefined,
      [trendBacktest, plainBacktest],
      null,
      'Trend 21/126d Weekly'
    );
    window.history.replaceState(null, '', `/backtest/chart?${params.toString()}`);

    mockedRunBacktest.mockImplementation(async (req) => {
      const base = makeResponseFor(req);
      if (req.portfolio.name !== 'Trend Core') return base;
      return {
        ...base,
        portfolio: {
          ...base.portfolio,
          metrics: { ...base.portfolio.metrics, sharpe_ratio: 1.5 },
          strategies: ['Trend 21/126d Weekly'],
          rebalance_count: 1,
          rebalance_events: [
            {
              date: '2024-01-03',
              portfolio_value: 10400,
              triggers: [{ kind: 'signal', strategy: 'Trend 21/126d Weekly' }],
              weights_before: { VT: 60, GLDM: 40 },
              weights_after: { VT: 60, GLDM: 40 },
            },
          ],
          strategy_telemetry: [
            {
              date: '2024-01-02',
              gross_exposure_pct: 100,
              trend_exposure: 1,
              ticker_trend_exposure: { VT: 1, GLDM: 1 },
            },
            {
              date: '2024-01-03',
              gross_exposure_pct: 50,
              trend_exposure: 0.5,
              ticker_trend_exposure: { VT: 1, GLDM: 0 },
            },
          ],
        },
      };
    });

    render(<App />);

    const growthSection = await waitFor(() => {
      const el = document.getElementById('growth-chart-section');
      expect(el).not.toBeNull();
      return el!;
    });

    const trendBtn = await within(growthSection).findByRole('button', {
      name: /^Trend 21\/126d Weekly/i,
    });
    const allBtn = within(growthSection).getByRole('button', { name: /^All \(/i });

    expect(trendBtn).toHaveAttribute('aria-pressed', 'true');
    expect(allBtn).toHaveAttribute('aria-pressed', 'false');
    const shadingGroup = within(growthSection).getByRole('group', {
      name: /trend shading asset selector/i,
    });
    expect(within(shadingGroup).getByRole('button', { name: 'Portfolio' })).toBeEnabled();
    expect(parseChartUrlState(window.location.search).strategyFilter).toBe('Trend 21/126d Weekly');

    // Switching to another portfolio clears the URL strategy filter
    const selector = within(growthSection).getByLabelText(/selected backtest/i);
    const plainOpt = within(selector).getByRole('option', {
      name: /Plain 60\/40/i,
    }) as HTMLOptionElement;
    await user.selectOptions(selector, plainOpt.value);

    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).strategyFilter).toBeNull();
    });
  });

  it('navigates to Price Feeds, disables a built-in proxy, persists to URL and storage, and forwards price_feeds to /api/backtest', async () => {
    const user = userEvent.setup();
    render(<App />);

    await screen.findByRole('group', { name: /chart series toggles/i });
    const nav = screen.getByRole('navigation', { name: /main navigation/i });
    await user.click(within(nav).getByRole('link', { name: /price feeds/i }));
    expect(window.location.pathname).toBe('/price-feeds');

    const disableGldmBtn = await screen.findByRole('button', {
      name: 'Disable default price feed GLDM',
    });
    await user.click(disableGldmBtn);

    await waitFor(() => {
      expect(parseChartUrlState(window.location.search).priceFeedOverrides).toEqual({
        GLDM: { kind: 'direct' },
      });
    });

    await waitFor(() => {
      const hasOverrideCall = vi.mocked(runBacktest).mock.calls.some(([req]) => {
        return req.price_feeds?.GLDM?.kind === 'direct';
      });
      expect(hasOverrideCall).toBe(true);
    });
  });

  it('isolates shared ?d= pf price feeds from saved localStorage even when edited, and restores saved feeds on demand', async () => {
    const user = userEvent.setup();
    const savedLocal = {
      MYLOCAL: { kind: 'proxy' as const, source_symbol: 'SPY' },
    };
    window.localStorage.setItem(
      'portfolio-backtester:price-feeds:v1',
      JSON.stringify(savedLocal)
    );

    const sharedParams = buildChartSearchParams(
      ['VT'],
      {},
      'linear',
      true,
      undefined,
      [],
      null,
      null,
      {
        HYPE: { kind: 'proxy', source_symbol: 'dl:coingecko:hyperliquid', label: 'Hyperliquid' },
      }
    );
    window.history.replaceState(null, '', `/price-feeds?${sharedParams.toString()}`);

    render(<App />);

    expect(
      await screen.findByText(/viewing price feeds from a shared link/i)
    ).toBeInTheDocument();
    expect(screen.getByText('HYPE')).toBeInTheDocument();

    // Mutating a feed while viewing a shared link must NOT overwrite saved localStorage feeds
    await user.click(screen.getByRole('button', { name: 'Disable default price feed GLDM' }));
    expect(
      JSON.parse(window.localStorage.getItem('portfolio-backtester:price-feeds:v1') ?? '{}')
    ).toEqual(savedLocal);

    // Explicitly restoring saved feeds reloads MYLOCAL and clears the shared-link banner
    await user.click(screen.getByRole('button', { name: /restore saved feeds/i }));
    await waitFor(() => {
      expect(
        screen.queryByText(/viewing price feeds from a shared link/i)
      ).not.toBeInTheDocument();
    });
    expect(screen.getByText('MYLOCAL')).toBeInTheDocument();
    expect(screen.queryByText('HYPE')).not.toBeInTheDocument();
  });

  it('hydrates full ?d= portfolios, benchmarks, and chart UI on browser popstate without mutating localStorage', async () => {
    window.localStorage.clear();

    const portfolioA: Portfolio = {
      name: 'Alpha Shared Mix',
      slices: [
        { kind: 'ticker', symbol: 'VTI', weight: 60 },
        { kind: 'ticker', symbol: 'BND', weight: 40 },
      ],
    };
    const portfolioB: Portfolio = {
      name: 'Beta Shared Mix',
      slices: [
        { kind: 'ticker', symbol: 'QQQ', weight: 50 },
        { kind: 'ticker', symbol: 'GLDM', weight: 50 },
      ],
    };
    const backtestA: Backtest = {
      portfolio: portfolioA,
      overlay_strategies: [],
      benchmark_ticker: 'VT',
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };
    const backtestB: Backtest = {
      portfolio: portfolioB,
      overlay_strategies: [],
      benchmark_ticker: 'SPY',
      initial_capital: 10000,
      risk_free_rate: { kind: 'historical' },
      align_to_benchmarks: true,
      start_date: null,
      end_date: null,
    };

    const searchA = `?${buildChartSearchParams(
      ['VT'],
      { VT: false, [backtestKey(backtestA)]: false },
      'linear',
      true,
      { startDate: '', endDate: '' },
      [backtestA],
      backtestKey(backtestA),
      null
    ).toString()}`;

    const searchB = `?${buildChartSearchParams(
      ['SPY'],
      { SPY: false, [backtestKey(backtestB)]: false },
      'log',
      false,
      { startDate: '', endDate: '' },
      [backtestB],
      backtestKey(backtestB),
      null
    ).toString()}`;

    window.history.replaceState(null, '', `/backtest${searchA}`);

    render(<App />);

    const toggles = await screen.findByRole('group', { name: /chart series toggles/i });
    expect(within(toggles).getByRole('button', { name: 'Alpha Shared Mix' })).toBeInTheDocument();
    expect(within(toggles).queryByRole('button', { name: 'Beta Shared Mix' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^linear$/i })).toHaveAttribute('aria-pressed', 'true');
    expect(window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY)).toBeNull();

    // Simulate browser Forward/Back navigation to URL B
    window.history.replaceState(null, '', `/backtest${searchB}`);
    window.dispatchEvent(new PopStateEvent('popstate'));

    await waitFor(() => {
      const updatedToggles = screen.getByRole('group', { name: /chart series toggles/i });
      expect(within(updatedToggles).getByRole('button', { name: 'Beta Shared Mix' })).toBeInTheDocument();
      expect(
        within(updatedToggles).queryByRole('button', { name: 'Alpha Shared Mix' })
      ).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: /^log$/i })).toHaveAttribute('aria-pressed', 'true');
    });
    expect(parseChartUrlState(window.location.search).portfolios.map((p) => p.name)).toEqual([
      'Beta Shared Mix',
    ]);
    expect(window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY)).toBeNull();

    // Simulate browser Back navigation to URL A
    window.history.replaceState(null, '', `/backtest${searchA}`);
    window.dispatchEvent(new PopStateEvent('popstate'));

    await waitFor(() => {
      const restoredToggles = screen.getByRole('group', { name: /chart series toggles/i });
      expect(
        within(restoredToggles).getByRole('button', { name: 'Alpha Shared Mix' })
      ).toBeInTheDocument();
      expect(
        within(restoredToggles).queryByRole('button', { name: 'Beta Shared Mix' })
      ).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: /^linear$/i })).toHaveAttribute(
        'aria-pressed',
        'true'
      );
    });
    expect(window.localStorage.getItem(PORTFOLIOS_STORAGE_KEY)).toBeNull();
  });
});
