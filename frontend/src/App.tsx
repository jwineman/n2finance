import {
  Activity,
  Check,
  ExternalLink,
  GitBranch,
  Layers,
  Link2,
  MessageSquare,
  Plus,
  TrendingUp,
} from 'lucide-react';
import { lazy, Suspense, useCallback, useState } from 'react';
import { AppLink } from './components/AppLink';
import { BacktestWorkspace } from './components/BacktestWorkspace';
import {
  BacktestWorkspaceProvider,
  useBacktestWorkspace,
} from './context/BacktestWorkspaceContext';
import { DEFAULT_RISK_FREE_RATE_PCT } from './hooks/usePortfolioStore';
import { pathForPage } from './lib/chartUrlState';
import { resolveEffectivePriceFeeds } from './lib/domain/priceFeed';

export { DEFAULT_RISK_FREE_RATE_PCT };

const PortfoliosPage = lazy(() =>
  import('./components/PortfoliosPage').then((m) => ({ default: m.PortfoliosPage }))
);
const StrategyEditor = lazy(() =>
  import('./components/StrategyEditor').then((m) => ({ default: m.StrategyEditor }))
);
const PriceFeedsPage = lazy(() =>
  import('./components/PriceFeedsPage').then((m) => ({ default: m.PriceFeedsPage }))
);

function PageLoadingFallback() {
  return (
    <div className="flex h-64 items-center justify-center rounded-2xl border border-slate-800/80 bg-slate-900/50 text-xs text-slate-400">
      Loading page…
    </div>
  );
}

function AppShell() {
  const { state, actions } = useBacktestWorkspace();
  const {
    activePage,
    currentSearch,
    portfolios,
    strategies,
    priceFeedOverrides,
    priceFeedsFromUrl,
    portfolioFormState,
  } = state;
  const activePriceFeedCount = resolveEffectivePriceFeeds(priceFeedOverrides).filter(
    (entry) => entry.status !== 'disabled'
  ).length;
  const [linkCopied, setLinkCopied] = useState(false);

  const handleCopyShareLink = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(window.location.href);
      setLinkCopied(true);
      window.setTimeout(() => setLinkCopied(false), 2000);
    } catch {
      // Ignore clipboard failures in restricted contexts
    }
  }, []);

  return (
    <div className="min-h-screen bg-[#060a12] text-slate-100">
      <div className="pointer-events-none fixed inset-x-0 top-0 h-80 bg-[radial-gradient(ellipse_at_top,_rgba(16,185,129,0.09),_transparent_65%)]" />

      <header className="sticky top-0 z-30 border-b border-slate-800/80 bg-[#060a12]/85 backdrop-blur-md">
        <div className="mx-auto flex max-w-[1440px] flex-wrap items-center justify-between gap-3 px-4 py-3.5 sm:px-6">
          <AppLink
            href={`/${currentSearch}`}
            onNavigate={() => actions.navigateToPage('backtest', '/')}
            className="flex min-w-0 items-center gap-3 text-left transition hover:opacity-90"
          >
            <div className="flex h-9 w-9 items-center justify-center rounded-xl border border-emerald-500/40 bg-emerald-500/15 text-emerald-400 shadow-inner shadow-emerald-500/10">
              <TrendingUp className="h-5 w-5" />
            </div>
            <div>
              <h1 className="text-base font-bold tracking-tight text-white">
                Portfolio Backtester
              </h1>
              <p className="hidden text-[11px] text-slate-400 md:block">
                Free Daily Portfolio Backtester · Full History · Rebalancing, Trend, Risk Parity
                &amp; Tax Drag
              </p>
            </div>
          </AppLink>

          <div className="flex flex-wrap items-center gap-2 sm:gap-2.5">
            <button
              type="button"
              onClick={actions.handleOpenCreateBacktest}
              className="inline-flex cursor-pointer items-center gap-1.5 rounded-xl bg-emerald-500 px-4 py-2 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99]"
            >
              <Plus className="h-4 w-4 stroke-[2.5]" />
              Create Backtest
            </button>

            <button
              type="button"
              onClick={() => void handleCopyShareLink()}
              aria-label={linkCopied ? 'Link Copied' : 'Share Backtest Link'}
              title="Copy shareable link with your current page and enabled backtests"
              className={`inline-flex cursor-pointer items-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-semibold transition ${
                linkCopied
                  ? 'border-emerald-500/50 bg-emerald-500/15 text-emerald-300'
                  : 'border-slate-700/80 bg-slate-800/60 text-slate-200 hover:border-slate-600 hover:bg-slate-800 hover:text-white'
              }`}
            >
              {linkCopied ? (
                <>
                  <Check className="h-3.5 w-3.5" />
                  Link Copied
                </>
              ) : (
                <>
                  <Link2 className="h-3.5 w-3.5" />
                  <span className="hidden sm:inline">Share Backtest Link</span>
                  <span className="sm:hidden">Share</span>
                </>
              )}
            </button>
          </div>
        </div>
      </header>

      <div className="relative mx-auto flex max-w-[1440px] flex-col gap-6 px-4 py-6 sm:px-6 lg:flex-row lg:items-start">
        <aside className="w-full shrink-0 lg:sticky lg:top-20 lg:w-52">
          <nav
            aria-label="Main navigation"
            className="flex flex-row gap-1.5 overflow-x-auto rounded-2xl border border-slate-800/90 bg-slate-900/75 p-2 shadow-xl shadow-black/30 backdrop-blur lg:flex-col"
          >
            <AppLink
              href={`${pathForPage('backtest')}${currentSearch}`}
              aria-current={activePage === 'backtest' ? 'page' : undefined}
              onNavigate={() => actions.navigateToPage('backtest')}
              className={`flex flex-1 shrink-0 items-center justify-between gap-2 whitespace-nowrap rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'backtest'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <TrendingUp className="h-4 w-4" />
                Backtest
              </span>
            </AppLink>
            <AppLink
              href={`${pathForPage('portfolios')}${currentSearch}`}
              aria-current={activePage === 'portfolios' ? 'page' : undefined}
              onNavigate={() => actions.navigateToPage('portfolios')}
              className={`flex flex-1 shrink-0 items-center justify-between gap-2 whitespace-nowrap rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'portfolios'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <Layers className="h-4 w-4" />
                Portfolios
              </span>
              <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                {portfolios.length}
              </span>
            </AppLink>
            <AppLink
              href={`${pathForPage('strategies')}${currentSearch}`}
              aria-current={activePage === 'strategies' ? 'page' : undefined}
              onNavigate={() => actions.navigateToPage('strategies')}
              className={`flex flex-1 shrink-0 items-center justify-between gap-2 whitespace-nowrap rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'strategies'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <Activity className="h-4 w-4" />
                Strategies
              </span>
              <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                {strategies.length}
              </span>
            </AppLink>
            <AppLink
              href={`${pathForPage('price_feeds')}${currentSearch}`}
              aria-current={activePage === 'price_feeds' ? 'page' : undefined}
              onNavigate={() => actions.navigateToPage('price_feeds')}
              className={`flex flex-1 shrink-0 items-center justify-between gap-2 whitespace-nowrap rounded-xl px-3 py-2 text-xs font-semibold transition lg:flex-none ${
                activePage === 'price_feeds'
                  ? 'bg-emerald-500/20 text-emerald-300 shadow-sm shadow-emerald-500/10'
                  : 'text-slate-400 hover:bg-slate-800/60 hover:text-slate-100'
              }`}
            >
              <span className="inline-flex items-center gap-2">
                <GitBranch className="h-4 w-4" />
                Price Feeds
              </span>
              <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                {activePriceFeedCount}
              </span>
            </AppLink>
            <div className="hidden lg:my-1 lg:block lg:border-t lg:border-slate-800/80" />
            <a
              href="https://github.com/jwineman/portfolio-backtester/issues"
              target="_blank"
              rel="noopener noreferrer"
              className="flex flex-1 shrink-0 items-center justify-between gap-2 whitespace-nowrap rounded-xl px-3 py-2 text-xs font-semibold text-slate-400 transition hover:bg-slate-800/60 hover:text-slate-100 lg:flex-none"
            >
              <span className="inline-flex items-center gap-2">
                <MessageSquare className="h-4 w-4" />
                Feedback?
              </span>
              <ExternalLink className="h-3 w-3 text-slate-500" aria-hidden="true" />
            </a>
          </nav>
        </aside>

        <main className="min-w-0 flex-1 space-y-6">
          {activePage === 'portfolios' && (
            <Suspense fallback={<PageLoadingFallback />}>
              <PortfoliosPage
                portfolios={portfolios}
                strategies={strategies}
                formState={portfolioFormState}
                onFormStateChange={actions.setPortfolioFormState}
                onSavePortfolio={actions.handleSaveBasePortfolio}
                onDeletePortfolio={actions.handleDeleteBasePortfolio}
                onManageStrategies={() => actions.navigateToPage('strategies')}
              />
            </Suspense>
          )}

          {activePage === 'strategies' && (
            <Suspense fallback={<PageLoadingFallback />}>
              <StrategyEditor
                strategies={strategies}
                portfolios={portfolios}
                onSaveStrategy={actions.handleSaveStrategy}
                onDeleteStrategy={actions.handleDeleteStrategy}
              />
            </Suspense>
          )}

          {activePage === 'price_feeds' && (
            <Suspense fallback={<PageLoadingFallback />}>
              <PriceFeedsPage
                priceFeedOverrides={priceFeedOverrides}
                isViewingSharedFeeds={priceFeedsFromUrl}
                portfolios={portfolios}
                onSavePriceFeed={actions.handleSavePriceFeed}
                onDisableOrDeletePriceFeed={actions.handleDisableOrDeletePriceFeed}
                onResetPriceFeed={actions.handleResetPriceFeed}
                onResetAllPriceFeeds={actions.handleResetAllPriceFeeds}
                onRestoreSavedPriceFeeds={actions.handleRestoreSavedPriceFeeds}
                onSaveSharedPriceFeeds={actions.handleSaveSharedPriceFeeds}
              />
            </Suspense>
          )}

          {activePage === 'backtest' && <BacktestWorkspace />}
        </main>
      </div>

      <footer className="border-t border-slate-800/80 bg-[#060a12]/80">
        <div className="mx-auto flex max-w-[1440px] flex-col gap-2 px-4 py-5 text-xs text-slate-400 sm:flex-row sm:items-center sm:justify-between sm:px-6">
          <p>
            Free, open-source daily portfolio &amp; asset allocation backtester — full historical
            lookbacks with no paywalls or account required, including return stacking, rebalancing,
            risk parity, trend following, volatility targeting, leverage, DCA, DRIP, and annual
            after-tax drag.
          </p>
          <div className="flex shrink-0 flex-wrap items-center gap-4 text-[11px]">
            <a
              href="https://github.com/jwineman/portfolio-backtester"
              target="_blank"
              rel="noopener noreferrer"
              className="text-slate-300 transition hover:text-emerald-300"
            >
              Open Source on GitHub
            </a>
            <a
              href="https://github.com/jwineman/portfolio-backtester/issues"
              target="_blank"
              rel="noopener noreferrer"
              className="text-slate-300 transition hover:text-emerald-300"
            >
              Issues &amp; Feedback
            </a>
          </div>
        </div>
      </footer>
    </div>
  );
}

export default function App() {
  return (
    <BacktestWorkspaceProvider>
      <AppShell />
    </BacktestWorkspaceProvider>
  );
}
