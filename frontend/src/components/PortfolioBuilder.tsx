import {
  Check,
  ChevronDown,
  ChevronUp,
  Layers,
  Play,
  Plus,
  X,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { isValidTickerSymbol } from '../lib/chartUrlState';
import type { Portfolio } from '../lib/portfolioStore';
import {
  collectNestedBuiltInStrategies,
  computePortfolioLeafAllocations,
  formatBacktestDisplayName,
  formatStrategySummary,
  portfolioKey,
  portfoliosUsingStrategy,
  strategyKey,
} from '../lib/strategyStore';
import type { RiskFreeRate, Strategy } from '../types';
import { formatWeightPct } from '../utils';
import { DisabledTooltip } from './DisabledTooltip';

const DEFAULT_FIXED_RF_PCT = 4.36;

export interface TestRunConfig {
  selectedPortfolioKey: string;
  strategies: Strategy[];
  benchmarkTicker: string;
  alignToBenchmarks: boolean;
  initialCapital: string;
  riskFreeRate: RiskFreeRate;
}

function sanitizeNumericInput(raw: string): string {
  const cleaned = raw.replace(/[^0-9.]/g, '');
  const firstDot = cleaned.indexOf('.');
  if (firstDot === -1) return cleaned;
  return `${cleaned.slice(0, firstDot + 1)}${cleaned.slice(firstDot + 1).replace(/\./g, '')}`;
}

function formatDollarInput(raw: string): string {
  const clean = sanitizeNumericInput(raw);
  if (!clean) return '';
  const [intPart, decPart] = clean.split('.');
  const formattedInt = intPart ? Number(intPart).toLocaleString('en-US') : '0';
  return decPart !== undefined ? `$${formattedInt}.${decPart}` : `$${formattedInt}`;
}

interface PortfolioBuilderProps {
  config: TestRunConfig;
  onChange: (next: TestRunConfig) => void;
  onRun: () => void;
  loading: boolean;
  portfolios: readonly Portfolio[];
  strategies?: readonly Strategy[];
  onDeletePortfolio?: (portfolio: Portfolio) => void;
  onDeleteStrategy?: (targetKey: string) => void;
  onManagePortfolios?: () => void;
  onManageStrategies?: () => void;
  expanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
}

export function PortfolioBuilder({
  config,
  onChange,
  onRun,
  loading,
  portfolios,
  strategies = [],
  onDeletePortfolio,
  onDeleteStrategy,
  onManagePortfolios,
  onManageStrategies,
  expanded,
  onExpandedChange,
}: PortfolioBuilderProps) {
  const [internalExpanded, setInternalExpanded] = useState(false);
  const [fixedRateDraft, setFixedRateDraft] = useState(() =>
    config.riskFreeRate.kind === 'fixed'
      ? String(config.riskFreeRate.rate_pct)
      : String(DEFAULT_FIXED_RF_PCT)
  );

  const isHistoricalRf = config.riskFreeRate.kind === 'historical';
  const displayedFixedRate =
    config.riskFreeRate.kind === 'fixed'
      ? parseFloat(fixedRateDraft) === config.riskFreeRate.rate_pct
        ? fixedRateDraft
        : String(config.riskFreeRate.rate_pct)
      : fixedRateDraft;

  const isExpanded = expanded ?? internalExpanded;
  const toggleExpanded = () => {
    const next = !isExpanded;
    setInternalExpanded(next);
    onExpandedChange?.(next);
  };

  const selectedPortfolio = useMemo(
    () =>
      portfolios.find((p) => portfolioKey(p) === config.selectedPortfolioKey) ??
      portfolios[0] ??
      null,
    [portfolios, config.selectedPortfolioKey]
  );

  const nativeStrategies = useMemo(
    () => selectedPortfolio?.strategies ?? [],
    [selectedPortfolio]
  );

  const nestedBuiltInStrategies = useMemo(
    () => (selectedPortfolio ? collectNestedBuiltInStrategies(selectedPortfolio) : []),
    [selectedPortfolio]
  );

  const hasBuiltInStrategies =
    nativeStrategies.length > 0 || nestedBuiltInStrategies.length > 0;

  const nativeStrategyKeySet = useMemo(
    () => new Set(nativeStrategies.map(strategyKey)),
    [nativeStrategies]
  );

  const selectedStrategies = useMemo(
    () => config.strategies.filter((s) => !nativeStrategyKeySet.has(strategyKey(s))),
    [config.strategies, nativeStrategyKeySet]
  );

  const selectedStrategyKeySet = useMemo(
    () => new Set(selectedStrategies.map(strategyKey)),
    [selectedStrategies]
  );

  const previewName = useMemo(() => {
    if (!selectedPortfolio) return null;
    return formatBacktestDisplayName(selectedPortfolio.name, selectedStrategies);
  }, [selectedPortfolio, selectedStrategies]);

  const cleanBenchmarkTicker = config.benchmarkTicker.trim().toUpperCase();
  const hasValidBenchmark = isValidTickerSymbol(cleanBenchmarkTicker);
  const canRun = !loading && selectedPortfolio !== null && hasValidBenchmark;
  const runDisabledReason = canRun
    ? null
    : loading
      ? 'Backtest is currently running.'
      : selectedPortfolio === null
        ? 'Create a portfolio first to run a backtest.'
        : cleanBenchmarkTicker.length === 0
          ? 'Enter a benchmark ticker (e.g. VT or SPY) to run a backtest.'
          : 'Enter a valid benchmark ticker symbol (e.g. VT, SPY, BRK-B).';

  const toggleStrategyAttachment = (strategy: Strategy) => {
    const key = strategyKey(strategy);
    const nextStrategies = selectedStrategyKeySet.has(key)
      ? selectedStrategies.filter((s) => strategyKey(s) !== key)
      : [...selectedStrategies, strategy];
    onChange({ ...config, strategies: nextStrategies });
  };

  return (
    <div
      id="custom-portfolio-builder"
      className="scroll-mt-20 rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30 backdrop-blur"
    >
      {/* Collapsible Header */}
      <button
        type="button"
        onClick={toggleExpanded}
        aria-expanded={isExpanded}
        aria-controls="custom-portfolio-panel"
        className="flex w-full items-center justify-between gap-3 text-left transition hover:opacity-90"
      >
        <div>
          <h2 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
            Create Backtest
          </h2>
          <p className="mt-0.5 text-xs text-slate-400">
            Pick a saved portfolio, attach optional strategies, and click Test to plot on the chart
            below.
          </p>
        </div>
        <span className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-slate-700/80 bg-slate-800/60 px-2.5 py-1 text-xs font-medium text-slate-300">
          {isExpanded ? (
            <>
              Hide
              <ChevronUp className="h-3.5 w-3.5" />
            </>
          ) : (
            <>
              Show
              <ChevronDown className="h-3.5 w-3.5" />
            </>
          )}
        </span>
      </button>

      {isExpanded && (
        <div id="custom-portfolio-panel" className="mt-4 border-t border-slate-800/80 pt-4">
          <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)]">
            {/* Left: Pick a Preexisting Base Portfolio */}
            <div className="min-w-0 space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Layers className="h-3.5 w-3.5 text-sky-400" />
                  <span className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
                    Portfolio
                  </span>
                </div>
                {onManagePortfolios && (
                  <button
                    type="button"
                    onClick={onManagePortfolios}
                    className="text-[11px] font-medium text-emerald-400 transition hover:text-emerald-300"
                  >
                    Manage Portfolios →
                  </button>
                )}
              </div>

              {portfolios.length === 0 ? (
                <div className="rounded-xl border border-dashed border-slate-800 px-4 py-6 text-center">
                  <p className="text-xs text-slate-400">
                    No saved portfolios yet. Create a base portfolio first.
                  </p>
                  {onManagePortfolios && (
                    <button
                      type="button"
                      onClick={onManagePortfolios}
                      className="mt-3 inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/15 px-3 py-1.5 text-xs font-semibold text-emerald-300 transition hover:bg-emerald-500/25"
                    >
                      <Plus className="h-3.5 w-3.5" />
                      Create Portfolio
                    </button>
                  )}
                </div>
              ) : (
                <div
                  role="group"
                  aria-label="Saved portfolios"
                  className="grid grid-cols-1 gap-2 sm:grid-cols-[repeat(2,minmax(0,1fr))]"
                >
                  {portfolios.map((portfolio) => {
                    const pKey = portfolioKey(portfolio);
                    const isSelected =
                      selectedPortfolio !== null && portfolioKey(selectedPortfolio) === pKey;
                    const builtInCount =
                      (portfolio.strategies?.length ?? 0) +
                      collectNestedBuiltInStrategies(portfolio).length;
                    return (
                      <div
                        key={pKey}
                        className={`flex min-w-0 items-start justify-between gap-2 rounded-xl border p-2.5 transition ${
                          isSelected
                            ? 'border-emerald-500/70 bg-emerald-500/15 text-emerald-100 shadow-sm shadow-emerald-500/15'
                            : 'border-slate-800/90 bg-slate-900/60 text-slate-300 hover:border-slate-700 hover:bg-slate-900'
                        }`}
                      >
                        <button
                          type="button"
                          aria-pressed={isSelected}
                          onClick={() =>
                            onChange({ ...config, selectedPortfolioKey: pKey })
                          }
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="flex items-center gap-1.5">
                            {isSelected && <Check className="h-3.5 w-3.5 shrink-0 text-emerald-400" />}
                            <span className="truncate font-mono text-xs font-semibold">
                              {portfolio.name}
                            </span>
                            {builtInCount > 0 && (
                              <span className="shrink-0 rounded-full border border-sky-500/40 bg-sky-500/15 px-1.5 py-0.5 font-mono text-[9px] font-medium text-sky-300">
                                {builtInCount} built-in
                              </span>
                            )}
                          </div>
                          <div className="mt-1 truncate font-mono text-[10px] text-slate-400">
                            {computePortfolioLeafAllocations(portfolio)
                              .map((a) => `${formatWeightPct(a.weight)} ${a.ticker}`)
                              .join(' · ')}
                          </div>
                        </button>
                        {onDeletePortfolio && (
                          <button
                            type="button"
                            onClick={() => onDeletePortfolio(portfolio)}
                            aria-label={`Remove saved portfolio ${portfolio.name}`}
                            title={`Remove ${portfolio.name} from local storage`}
                            className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-slate-500 transition hover:bg-rose-500/20 hover:text-rose-300"
                          >
                            <X className="h-3 w-3" />
                          </button>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

            {/* Right: Optional Strategies, Parameters & Test Button */}
            <div className="flex min-w-0 flex-col justify-between space-y-4 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
              <div className="space-y-4">
                {/* Built-in Portfolio & Nested Sub-Portfolio / Slice Strategies (read-only native rules) */}
                {hasBuiltInStrategies && (
                  <div className="space-y-2 border-b border-slate-800/70 pb-3">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-2">
                        <span className="text-xs font-semibold tracking-wider text-sky-200 uppercase">
                          Built-in Portfolio Strategies
                        </span>
                        <span className="rounded-full bg-sky-500/15 px-2 py-0.5 font-mono text-[10px] font-semibold text-sky-300">
                          {nativeStrategies.length + nestedBuiltInStrategies.length} native
                        </span>
                      </div>
                      <span className="text-[10px] text-slate-500">Included automatically</span>
                    </div>
                    <div
                      role="list"
                      aria-label="Built-in portfolio strategies"
                      className="flex flex-wrap gap-1.5"
                    >
                      {nativeStrategies.map((strat) => (
                        <span
                          key={strategyKey(strat)}
                          role="listitem"
                          title={`Built-in strategy: ${formatStrategySummary(strat)}`}
                          className="inline-flex items-center gap-1.5 rounded-full border border-sky-500/45 bg-sky-500/15 px-2.5 py-1 font-mono text-[11px] text-sky-100"
                        >
                          <Check className="h-3 w-3 text-sky-300" />
                          {strat.name}
                        </span>
                      ))}
                      {nestedBuiltInStrategies.map(({ scope, strategy }, idx) => (
                        <span
                          key={`${scope}:${strategyKey(strategy)}:${idx}`}
                          role="listitem"
                          title={`${scope} built-in strategy: ${formatStrategySummary(strategy)}`}
                          className="inline-flex items-center gap-1.5 rounded-full border border-violet-500/45 bg-violet-500/15 px-2.5 py-1 font-mono text-[11px] text-violet-100"
                        >
                          <Check className="h-3 w-3 text-violet-300" />
                          {scope}: {strategy.name}
                        </span>
                      ))}
                    </div>
                  </div>
                )}

                {/* User-Added Overlay Strategies */}
                <div className="space-y-2 border-b border-slate-800/70 pb-3">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
                        {hasBuiltInStrategies ? 'Add Overlay Strategies' : 'Optional Strategies'}
                      </span>
                      {strategies.length > 0 && (
                        <span
                          className={`rounded-full px-2 py-0.5 font-mono text-[10px] font-semibold ${
                            selectedStrategies.length > 0
                              ? 'bg-emerald-500/20 text-emerald-300'
                              : 'bg-slate-800 text-slate-400'
                          }`}
                        >
                          {selectedStrategies.length > 0
                            ? `${selectedStrategies.length} added`
                            : hasBuiltInStrategies
                              ? 'None added'
                              : 'Buy & Hold'}
                        </span>
                      )}
                    </div>
                    {onManageStrategies && (
                      <button
                        type="button"
                        onClick={onManageStrategies}
                        className="text-[11px] font-medium text-emerald-400 transition hover:text-emerald-300"
                      >
                        Manage Strategies →
                      </button>
                    )}
                  </div>

                  {strategies.length === 0 ? (
                    <p className="text-[11px] text-slate-500">
                      Buy &amp; Hold by default — create reusable Rebalance, Risk Parity, Trend, Vol
                      Targeting, or DCA rules in Strategies.
                    </p>
                  ) : (
                    <div className="space-y-1.5">
                      <div className="flex flex-wrap gap-1.5">
                        {strategies
                          .filter((strategy) => !nativeStrategyKeySet.has(strategyKey(strategy)))
                          .map((strategy) => {
                            const key = strategyKey(strategy);
                            const attached = selectedStrategyKeySet.has(key);
                            const usedBy = portfoliosUsingStrategy(portfolios, key);
                            const isInUse = usedBy.length > 0;
                            return (
                              <div
                                key={key}
                                className={`inline-flex items-center rounded-full border font-mono text-[11px] transition ${
                                  attached
                                    ? 'border-emerald-500/70 bg-emerald-500/20 text-emerald-100 shadow-sm shadow-emerald-500/15'
                                    : 'border-dashed border-slate-700 bg-slate-900/50 text-slate-400 hover:border-emerald-500/50 hover:bg-emerald-500/5 hover:text-slate-200'
                                }`}
                              >
                                <button
                                  type="button"
                                  aria-pressed={attached}
                                  onClick={() => toggleStrategyAttachment(strategy)}
                                  title={`${attached ? 'Added overlay — click to remove' : 'Click to add overlay strategy'}: ${formatStrategySummary(strategy)}`}
                                  className={`inline-flex items-center gap-1.5 py-1 pl-2.5 transition ${
                                    onDeleteStrategy ? 'pr-1.5' : 'pr-2.5'
                                  }`}
                                >
                                  {attached ? (
                                    <Check className="h-3 w-3 text-emerald-300" />
                                  ) : (
                                    <Plus className="h-3 w-3 text-slate-500" />
                                  )}
                                  {strategy.name}
                                </button>
                                {onDeleteStrategy && (
                                  <DisabledTooltip
                                    reason={
                                      isInUse
                                        ? `Cannot delete — used by ${usedBy.map((p) => p.name).join(', ')}`
                                        : null
                                    }
                                    align="right"
                                  >
                                    <button
                                      type="button"
                                      disabled={isInUse}
                                      onClick={() => onDeleteStrategy(key)}
                                      aria-label={`Remove saved strategy ${strategy.name}`}
                                      title={
                                        isInUse
                                          ? `Cannot delete — used by ${usedBy.map((p) => p.name).join(', ')}`
                                          : `Remove ${strategy.name} from local storage`
                                      }
                                      className={`mr-1 flex h-4 w-4 items-center justify-center rounded-full transition hover:bg-rose-500/20 hover:text-rose-300 disabled:cursor-not-allowed disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-slate-500 ${
                                        attached ? 'text-emerald-200/70' : 'text-slate-500'
                                      }`}
                                    >
                                      <X className="h-2.5 w-2.5" />
                                    </button>
                                  </DisabledTooltip>
                                )}
                              </div>
                            );
                          })}
                      </div>
                      {strategies.every((s) => nativeStrategyKeySet.has(strategyKey(s))) && (
                        <p className="text-[11px] text-slate-500">
                          All saved strategies are already built into this portfolio — create a DCA
                          or Rebalance rule on Strategies to add an overlay.
                        </p>
                      )}
                      {selectedStrategies.length + nativeStrategies.length > 1 && (
                        <p className="text-[10px] text-slate-500">
                          Strategies run in canonical order (DCA → Risk Parity → Trend → Vol
                          Targeting → Rebalance), with native rules ordered before overlays in the
                          same phase.
                        </p>
                      )}
                    </div>
                  )}
                </div>

                <div className="flex items-center justify-between gap-2">
                  <div>
                    <label
                      htmlFor="benchmark-ticker-input"
                      className="block text-xs font-medium text-slate-200"
                    >
                      Benchmark Ticker <span className="text-rose-400" aria-hidden="true">*</span>
                    </label>
                    <p className="text-[11px] text-slate-500">
                      Required — plotted on the graph and compared in the KPI cards
                    </p>
                  </div>
                  <div className="relative w-28 shrink-0">
                    <input
                      id="benchmark-ticker-input"
                      type="text"
                      required
                      placeholder="VT"
                      value={config.benchmarkTicker}
                      onChange={(e) =>
                        onChange({
                          ...config,
                          benchmarkTicker: e.target.value.toUpperCase().replace(/\s+/g, ''),
                        })
                      }
                      aria-label="Benchmark Ticker"
                      aria-invalid={!hasValidBenchmark}
                      className={`w-full rounded-lg border bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 uppercase placeholder:text-slate-600 focus:outline-none ${
                        hasValidBenchmark
                          ? 'border-slate-700/80 focus:border-emerald-500'
                          : 'border-rose-500/60 focus:border-rose-400'
                      }`}
                    />
                  </div>
                </div>

                <div className="flex items-center justify-between gap-2">
                  <div>
                    <span className="text-xs font-medium text-slate-200">Sync Start Dates</span>
                    <p className="text-[11px] text-slate-500">
                      Begin every strategy on the latest shared date
                    </p>
                  </div>
                  <div
                    role="group"
                    aria-label="Sync Start Dates"
                    className="inline-flex shrink-0 rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs"
                  >
                    <button
                      type="button"
                      aria-pressed={config.alignToBenchmarks}
                      onClick={() => onChange({ ...config, alignToBenchmarks: true })}
                      className={`rounded-md px-2.5 py-1 font-medium transition ${
                        config.alignToBenchmarks
                          ? 'bg-emerald-500/20 text-emerald-300'
                          : 'text-slate-400 hover:text-slate-200'
                      }`}
                    >
                      Synced
                    </button>
                    <button
                      type="button"
                      aria-pressed={!config.alignToBenchmarks}
                      onClick={() => onChange({ ...config, alignToBenchmarks: false })}
                      className={`rounded-md px-2.5 py-1 font-medium transition ${
                        !config.alignToBenchmarks
                          ? 'bg-slate-800 text-slate-100'
                          : 'text-slate-400 hover:text-slate-200'
                      }`}
                    >
                      Full History
                    </button>
                  </div>
                </div>

                <div className="grid grid-cols-2 items-start gap-3 border-t border-slate-800/70 pt-3">
                  <div>
                    <div className="flex h-6 items-center">
                      <label
                        htmlFor="initial-capital-input"
                        className="block text-[11px] font-medium text-slate-400"
                      >
                        Initial Capital
                      </label>
                    </div>
                    <input
                      id="initial-capital-input"
                      type="text"
                      inputMode="decimal"
                      placeholder="$10,000"
                      value={formatDollarInput(config.initialCapital)}
                      onChange={(e) =>
                        onChange({
                          ...config,
                          initialCapital: sanitizeNumericInput(e.target.value),
                        })
                      }
                      className="tabular-nums mt-1.5 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                    />
                  </div>
                  <div>
                    <div className="flex h-6 items-center justify-between gap-1">
                      <label
                        htmlFor="risk-free-rate-input"
                        className="block text-[11px] font-medium text-slate-400"
                      >
                        Risk-Free Rate (%)
                      </label>
                      <div className="inline-flex rounded-md border border-slate-700/80 bg-slate-950 p-0.5 text-[10px]">
                        <button
                          type="button"
                          onClick={() =>
                            onChange({ ...config, riskFreeRate: { kind: 'historical' } })
                          }
                          className={`rounded px-1.5 py-0.5 font-medium transition ${
                            isHistoricalRf
                              ? 'bg-emerald-500/20 text-emerald-300'
                              : 'text-slate-400 hover:text-slate-200'
                          }`}
                        >
                          Historical
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            const parsed = parseFloat(fixedRateDraft);
                            onChange({
                              ...config,
                              riskFreeRate: {
                                kind: 'fixed',
                                rate_pct: Number.isFinite(parsed) ? parsed : DEFAULT_FIXED_RF_PCT,
                              },
                            });
                          }}
                          className={`rounded px-1.5 py-0.5 font-medium transition ${
                            !isHistoricalRf
                              ? 'bg-slate-800 text-slate-100'
                              : 'text-slate-400 hover:text-slate-200'
                          }`}
                        >
                          Fixed
                        </button>
                      </div>
                    </div>
                    <input
                      id="risk-free-rate-input"
                      type="number"
                      min="0"
                      max="15"
                      step="0.01"
                      disabled={isHistoricalRf}
                      value={displayedFixedRate}
                      onChange={(e) => {
                        const raw = e.target.value;
                        setFixedRateDraft(raw);
                        const parsed = parseFloat(raw);
                        onChange({
                          ...config,
                          riskFreeRate: {
                            kind: 'fixed',
                            rate_pct: Number.isFinite(parsed) ? parsed : 0,
                          },
                        });
                      }}
                      className="tabular-nums mt-1.5 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none disabled:cursor-not-allowed disabled:opacity-50"
                    />
                    {isHistoricalRf && (
                      <p className="mt-1 text-[10px] text-slate-500">
                        Using daily historical 3M U.S. T-bill yield (^IRX)
                      </p>
                    )}
                  </div>
                </div>
              </div>

              <div className="space-y-2">
                {previewName && (
                  <p className="truncate px-1 font-mono text-[11px] text-slate-400">
                    Test label: <span className="text-emerald-300">{previewName}</span>
                  </p>
                )}
                <DisabledTooltip reason={runDisabledReason} block>
                  <button
                    type="button"
                    onClick={onRun}
                    disabled={!canRun}
                    title={runDisabledReason ?? undefined}
                    className="flex w-full items-center justify-center gap-2 rounded-xl bg-emerald-500 px-4 py-3 text-sm font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99] disabled:cursor-not-allowed disabled:bg-slate-800 disabled:text-slate-500 disabled:shadow-none"
                  >
                    {loading ? (
                      <>
                        <span className="h-4 w-4 animate-spin rounded-full border-2 border-slate-950 border-t-transparent" />
                        Running Backtest…
                      </>
                    ) : (
                      <>
                        <Play className="h-4 w-4 fill-current" />
                        Test
                      </>
                    )}
                  </button>
                </DisabledTooltip>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
