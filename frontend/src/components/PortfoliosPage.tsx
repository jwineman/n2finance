import { Check, Layers, Pencil, Plus, Save, SlidersHorizontal, Trash2, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTickerDisplayLabelsVersion } from '../hooks/useTickerDisplayLabel';
import {
  createDefaultPortfolioFormState,
  makePortfolioFormRowId as makeRowId,
  type PortfolioFormMode,
  type PortfolioFormRow,
  type PortfolioFormState,
} from '../lib/portfolioFormState';
import type { Portfolio } from '../lib/portfolioStore';
import {
  collectNestedBuiltInStrategies,
  computeEffectiveLeafAllocations,
  computePortfolioLeafAllocations,
  formatStrategySummary,
  isInlineTickerPortfolio,
  portfolioContainsKey,
  portfolioKey,
  portfoliosUsingPortfolio,
  strategyKey,
  type PortfolioSlice,
} from '../lib/strategyStore';
import { formatTickerDisplay, normalizeTickerSymbol } from '../lib/tickerSymbol';
import type { Strategy } from '../types';
import { formatWeightPct, HOLDING_COLORS } from '../utils';
import { DisabledTooltip } from './DisabledTooltip';
import { TickerAutocomplete } from './TickerAutocomplete';

export {
  createDefaultPortfolioFormState,
  type PortfolioFormMode,
  type PortfolioFormRow,
  type PortfolioFormState,
};

interface PortfoliosPageProps {
  portfolios: readonly Portfolio[];
  strategies?: readonly Strategy[];
  formState?: PortfolioFormState;
  onFormStateChange?: (
    updater: PortfolioFormState | ((prev: PortfolioFormState) => PortfolioFormState)
  ) => void;
  onSavePortfolio: (
    input: Portfolio,
    editingKey?: string | null
  ) => { ok: true } | { ok: false; error: string };
  onDeletePortfolio: (portfolio: Portfolio) => void;
  onManageStrategies?: () => void;
}

function uniqueStrategiesByKey(list: readonly Strategy[]): Strategy[] {
  const seen = new Set<string>();
  return list.filter((strat) => {
    const key = strategyKey(strat);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}

export function PortfoliosPage({
  portfolios,
  strategies = [],
  formState: controlledFormState,
  onFormStateChange,
  onSavePortfolio,
  onDeletePortfolio,
  onManageStrategies,
}: PortfoliosPageProps) {
  useTickerDisplayLabelsVersion();
  const [uncontrolledFormState, setUncontrolledFormState] = useState<PortfolioFormState>(() =>
    createDefaultPortfolioFormState()
  );
  const formState = controlledFormState ?? uncontrolledFormState;
  const setFormState = onFormStateChange ?? setUncontrolledFormState;
  const { mode, portfolioName, rows, nativeStrategies } = formState;
  const editingKey = mode.kind === 'edit' ? mode.key : null;
  const [saveError, setSaveError] = useState<string | null>(null);
  const [expandedStrategyRowId, setExpandedStrategyRowId] = useState<string | null>(null);

  const portfoliosByKey = useMemo(
    () => new Map(portfolios.map((p) => [portfolioKey(p), p])),
    [portfolios]
  );

  const selectedNativeKeys = useMemo(
    () => new Set(nativeStrategies.map(strategyKey)),
    [nativeStrategies]
  );

  const editingPortfolio = editingKey ? portfoliosByKey.get(editingKey) : undefined;

  const availableNativeStrategies = useMemo(
    () =>
      uniqueStrategiesByKey([
        ...strategies,
        ...(editingPortfolio?.strategies ?? []),
        ...nativeStrategies,
      ]),
    [strategies, editingPortfolio, nativeStrategies]
  );

  const editingSliceStrategies = useMemo(
    () =>
      editingPortfolio
        ? uniqueStrategiesByKey(
            editingPortfolio.slices.flatMap((slice) =>
              slice.kind === 'portfolio' && isInlineTickerPortfolio(slice.portfolio)
                ? (slice.portfolio.strategies ?? [])
                : []
            )
          )
        : [],
    [editingPortfolio]
  );

  const toggleNativeStrategy = (strategy: Strategy) => {
    const key = strategyKey(strategy);
    setSaveError(null);
    setFormState((prev) => ({
      ...prev,
      nativeStrategies: prev.nativeStrategies.some((item) => strategyKey(item) === key)
        ? prev.nativeStrategies.filter((item) => strategyKey(item) !== key)
        : [...prev.nativeStrategies, strategy],
    }));
  };

  // Any candidate portfolio whose tree already contains the portfolio being edited is excluded
  // to prevent self-nesting cycles (by construction, immutable value trees cannot be cyclic).
  const availableSubPortfolios = useMemo(
    () =>
      editingKey
        ? portfolios.filter((candidate) => !portfolioContainsKey(candidate, editingKey))
        : [...portfolios],
    [editingKey, portfolios]
  );

  const parsedWeights = rows.map((r) => {
    const val = parseFloat(r.weight);
    return Number.isFinite(val) && val > 0 ? val : 0;
  });
  const totalWeight = parsedWeights.reduce((acc, v) => acc + v, 0);
  const diffFrom100 = 100 - totalWeight;
  const isSumValid = Math.abs(diffFrom100) <= 0.01;

  const hasNestedPortfolio = rows.some((r) => r.kind === 'portfolio');
  const tickerRows = rows.filter((r) => r.kind === 'ticker');
  const tickerRowSignatures = tickerRows
    .map((r) => {
      const sym = normalizeTickerSymbol(r.ticker);
      if (!sym) return '';
      const stratSig = (r.strategies ?? []).map(strategyKey).sort().join('|');
      return `${sym}::${stratSig}`;
    })
    .filter(Boolean);
  const hasEmptyTarget = rows.some((r) =>
    r.kind === 'portfolio'
      ? !r.portfolioKey || !portfoliosByKey.has(r.portfolioKey)
      : r.ticker.trim().length === 0
  );
  const hasDuplicateTicker = new Set(tickerRowSignatures).size !== tickerRowSignatures.length;
  const hasInvalidWeight = rows.some((r) => {
    const v = parseFloat(r.weight);
    return !Number.isFinite(v) || v <= 0;
  });

  const effectiveLeafPreview = useMemo(() => {
    if (!hasNestedPortfolio) return [];
    const slices: PortfolioSlice[] = [];
    for (const row of rows) {
      const w = parseFloat(row.weight);
      if (!Number.isFinite(w) || w <= 0) continue;
      if (row.kind === 'portfolio' && row.portfolioKey) {
        const child = portfoliosByKey.get(row.portfolioKey);
        if (child) {
          slices.push({ kind: 'portfolio', portfolio: child, weight: w });
        }
      } else if (row.ticker.trim()) {
        slices.push({ kind: 'ticker', symbol: normalizeTickerSymbol(row.ticker), weight: w });
      }
    }
    return computeEffectiveLeafAllocations(slices);
  }, [hasNestedPortfolio, rows, portfoliosByKey]);

  const canSave =
    rows.length > 0 && isSumValid && !hasEmptyTarget && !hasDuplicateTicker && !hasInvalidWeight;
  const saveDisabledReason = canSave
    ? null
    : hasDuplicateTicker
      ? 'Duplicate tickers detected — combine them into one row.'
      : hasEmptyTarget
        ? 'Select a ticker or sub-portfolio for every row.'
        : hasInvalidWeight
          ? 'Enter a positive weight for every row.'
          : !isSumValid
            ? `Allocation weights must total 100% (currently ${formatWeightPct(totalWeight)}).`
            : 'Add at least one holding.';

  const updateRow = (id: string, patch: Partial<PortfolioFormRow>) => {
    setSaveError(null);
    setFormState((prev) => ({
      ...prev,
      rows: prev.rows.map((r) => (r.id === id ? { ...r, ...patch } : r)),
    }));
  };

  const toggleRowStrategy = (rowId: string, strategy: Strategy) => {
    const key = strategyKey(strategy);
    setSaveError(null);
    setFormState((prev) => ({
      ...prev,
      rows: prev.rows.map((r) => {
        if (r.id !== rowId) return r;
        const current = r.strategies ?? [];
        const next = current.some((s) => strategyKey(s) === key)
          ? current.filter((s) => strategyKey(s) !== key)
          : [...current, strategy];
        return { ...r, strategies: next };
      }),
    }));
  };

  const addRow = () => {
    const remaining = diffFrom100 > 0.01 ? Number(diffFrom100.toFixed(2)) : 0;
    setFormState((prev) => ({
      ...prev,
      rows: [
        ...prev.rows,
        {
          id: makeRowId(),
          kind: 'ticker',
          ticker: '',
          weight: remaining > 0 ? String(remaining) : '',
        },
      ],
    }));
  };

  const addSubPortfolioRow = () => {
    const remaining = diffFrom100 > 0.01 ? Number(diffFrom100.toFixed(2)) : 0;
    const defaultChildKey = availableSubPortfolios[0]
      ? portfolioKey(availableSubPortfolios[0])
      : '';
    setFormState((prev) => ({
      ...prev,
      rows: [
        ...prev.rows,
        {
          id: makeRowId(),
          kind: 'portfolio',
          ticker: '',
          portfolioKey: defaultChildKey,
          weight: remaining > 0 ? String(remaining) : '',
        },
      ],
    }));
  };

  const removeRow = (id: string) => {
    setFormState((prev) => ({
      ...prev,
      rows: prev.rows.length <= 1 ? prev.rows : prev.rows.filter((r) => r.id !== id),
    }));
  };

  const resetForm = () => {
    setFormState(createDefaultPortfolioFormState({ kind: 'create' }));
    setExpandedStrategyRowId(null);
    setSaveError(null);
  };

  const loadForEdit = (portfolio: Portfolio) => {
    setSaveError(null);
    setExpandedStrategyRowId(null);
    setFormState({
      mode: { kind: 'edit', key: portfolioKey(portfolio) },
      portfolioName: portfolio.name,
      nativeStrategies: [...(portfolio.strategies ?? [])],
      rows: portfolio.slices.map((slice) => {
        if (slice.kind === 'portfolio') {
          const childKey = portfolioKey(slice.portfolio);
          const savedMatch = portfoliosByKey.get(childKey);
          const treatAsInlineTicker =
            isInlineTickerPortfolio(slice.portfolio) &&
            !(savedMatch && savedMatch.name === slice.portfolio.name);
          if (treatAsInlineTicker && slice.portfolio.slices[0].kind === 'ticker') {
            return {
              id: makeRowId(),
              kind: 'ticker',
              ticker: slice.portfolio.slices[0].symbol,
              weight: String(Number(slice.weight.toFixed(4))),
              strategies: [...(slice.portfolio.strategies ?? [])],
            };
          }
          return {
            id: makeRowId(),
            kind: 'portfolio',
            ticker: '',
            portfolioKey: childKey,
            weight: String(Number(slice.weight.toFixed(4))),
          };
        }
        return {
          id: makeRowId(),
          kind: 'ticker',
          ticker: slice.symbol,
          weight: String(Number(slice.weight.toFixed(4))),
        };
      }),
    });
  };

  const handleSave = () => {
    if (!canSave) return;
    const slices: PortfolioSlice[] = [];
    for (const r of rows) {
      if (r.kind === 'portfolio') {
        const child = r.portfolioKey ? portfoliosByKey.get(r.portfolioKey) : undefined;
        if (!child) return;
        slices.push({
          kind: 'portfolio',
          portfolio: child,
          weight: parseFloat(r.weight),
        });
      } else {
        const symbol = normalizeTickerSymbol(r.ticker);
        const weight = parseFloat(r.weight);
        if (r.strategies && r.strategies.length > 0) {
          slices.push({
            kind: 'portfolio',
            weight,
            portfolio: {
              name: symbol,
              slices: [{ kind: 'ticker', symbol, weight: 100 }],
              strategies: r.strategies,
            },
          });
        } else {
          slices.push({
            kind: 'ticker',
            symbol,
            weight,
          });
        }
      }
    }
    const allocations = computeEffectiveLeafAllocations(slices);
    const autoLabel = allocations
      .map((a) => `${Number(a.weight.toFixed(1))}% ${formatTickerDisplay(a.ticker)}`)
      .join(' / ');
    const resolvedName = portfolioName.trim() || autoLabel || 'Custom Portfolio';

    const outcome = onSavePortfolio(
      {
        name: resolvedName,
        slices,
        ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
      },
      editingKey
    );
    if (!outcome.ok) {
      setSaveError(outcome.error);
      return;
    }
    resetForm();
  };

  return (
    <div className="rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30 backdrop-blur">
      <div className="mb-5 flex flex-wrap items-start justify-between gap-3 border-b border-slate-800/80 pb-4">
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
            Portfolios
          </h2>
          <p className="mt-0.5 text-xs text-slate-400">
            Define reusable portfolios (ETFs, nested sub-portfolios, and optional built-in
            strategies). Add backtest-level overlays like DCA or rebalancing on the Backtest page.
          </p>
        </div>
        <button
          type="button"
          onClick={resetForm}
          className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-xl bg-emerald-500 px-3.5 py-2 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99]"
        >
          <Plus className="h-4 w-4 stroke-[2.5]" aria-hidden="true" />
          Create Portfolio
        </button>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)]">
        {/* Left: Saved Portfolios List */}
        <div className="min-w-0 space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
              Saved Portfolios ({portfolios.length})
            </h3>
            <span className="shrink-0 text-[11px] text-slate-500">
              Allocations &amp; built-in strategies
            </span>
          </div>

          {portfolios.length === 0 ? (
            <p className="rounded-lg border border-dashed border-slate-800 px-4 py-6 text-center text-xs text-slate-500">
              No saved portfolios yet. Define a mix of tickers or sub-portfolios on the right, then
              test it with optional strategies on the Backtest page.
            </p>
          ) : (
            <div className="space-y-2">
              {portfolios.map((portfolio) => {
                const pKey = portfolioKey(portfolio);
                const nativeList = portfolio.strategies ?? [];
                const nestedStrategies = collectNestedBuiltInStrategies(portfolio);
                const usedBy = portfoliosUsingPortfolio(portfolios, pKey);
                const isInUse = usedBy.length > 0;
                const deleteDisabledReason = isInUse
                  ? `Cannot delete — used by ${usedBy.map((p) => p.name).join(', ')}`
                  : null;
                return (
                  <div
                    key={pKey}
                    className="flex items-start justify-between gap-2 rounded-xl border border-slate-800/90 bg-slate-900/70 px-3 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="truncate font-mono text-xs font-semibold text-slate-100">
                        {portfolio.name}
                      </div>
                      <div className="mt-0.5 break-words font-mono text-[11px] leading-relaxed text-slate-400">
                        {computePortfolioLeafAllocations(portfolio)
                          .map((a) => `${formatWeightPct(a.weight)} ${formatTickerDisplay(a.ticker)}`)
                          .join(' · ')}
                      </div>
                      {(nativeList.length > 0 || nestedStrategies.length > 0) && (
                        <div className="mt-1.5 flex flex-wrap gap-1">
                          {nativeList.map((strat) => (
                            <span
                              key={strategyKey(strat)}
                              title={`Built-in strategy: ${formatStrategySummary(strat)}`}
                              className="inline-flex items-center rounded-full border border-sky-500/35 bg-sky-500/10 px-2 py-0.5 font-mono text-[10px] text-sky-200"
                            >
                              {strat.name}
                            </span>
                          ))}
                          {nestedStrategies.map(({ scope, strategy }, idx) => (
                            <span
                              key={`${scope}:${strategyKey(strategy)}:${idx}`}
                              title={`${scope} built-in strategy: ${formatStrategySummary(strategy)}`}
                              className="inline-flex items-center rounded-full border border-violet-500/35 bg-violet-500/10 px-2 py-0.5 font-mono text-[10px] text-violet-200"
                            >
                              {scope}: {strategy.name}
                            </span>
                          ))}
                        </div>
                      )}
                      {isInUse && (
                        <div className="mt-1 truncate text-[10px] text-slate-500">
                          Used by: {usedBy.map((p) => p.name).join(', ')}
                        </div>
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        onClick={() => loadForEdit(portfolio)}
                        aria-label={`Edit ${portfolio.name}`}
                        className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-800 hover:text-slate-100"
                      >
                        <Pencil className="h-3.5 w-3.5" />
                      </button>
                      <DisabledTooltip reason={deleteDisabledReason} align="right">
                        <button
                          type="button"
                          disabled={isInUse}
                          onClick={() => {
                            if (editingKey === pKey) resetForm();
                            onDeletePortfolio(portfolio);
                          }}
                          aria-label={`Remove saved portfolio ${portfolio.name}`}
                          title={
                            deleteDisabledReason ?? `Remove ${portfolio.name} from local storage`
                          }
                          className="rounded-lg p-1.5 text-slate-500 transition hover:bg-rose-500/15 hover:text-rose-300 disabled:cursor-not-allowed disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-slate-500"
                        >
                          <X className="h-3.5 w-3.5" />
                        </button>
                      </DisabledTooltip>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        {/* Right: Create / Edit Base Portfolio Form */}
        <div className="min-w-0 space-y-4 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
              {editingKey ? 'Edit Portfolio' : 'Create Portfolio'}
            </h3>
            {editingKey && (
              <button
                type="button"
                onClick={resetForm}
                aria-label="Cancel editing portfolio"
                title="Cancel edit"
                className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-slate-700/80 bg-slate-900/80 text-slate-300 transition hover:border-slate-500 hover:bg-slate-800 hover:text-white"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            )}
          </div>

          <div>
            <label
              htmlFor="portfolio-name-input"
              className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
            >
              Portfolio Name
            </label>
            <input
              id="portfolio-name-input"
              type="text"
              maxLength={48}
              value={portfolioName}
              onChange={(e) => {
                const nextName = e.target.value;
                setFormState((prev) => ({ ...prev, portfolioName: nextName }));
                setSaveError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && canSave) handleSave();
              }}
              placeholder="e.g. Bogle 3-Fund"
              className={`mt-1.5 w-full rounded-xl border bg-slate-950/80 px-3 py-2 text-sm font-medium text-slate-100 placeholder:text-slate-600 focus:ring-1 focus:outline-none ${
                saveError
                  ? 'border-rose-500/80 focus:border-rose-400 focus:ring-rose-500'
                  : 'border-slate-700/80 focus:border-emerald-500 focus:ring-emerald-500'
              }`}
            />
            {saveError && (
              <p role="alert" className="mt-1.5 px-1 text-xs text-rose-400">
                {saveError}
              </p>
            )}
          </div>

          <div className="space-y-2.5">
            <div className="grid grid-cols-[1fr_110px_34px] gap-2 px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase">
              <span>Ticker / Sub-Portfolio</span>
              <span className="text-right">Allocation</span>
              <span />
            </div>

            <div className="rounded-xl border border-slate-800/80 bg-slate-950/50 px-3 py-2 text-[11px] leading-relaxed text-slate-400">
              <span className="font-semibold text-slate-300">Supported formats:</span>{' '}
              <span>
                Stocks/ETFs <code className="font-mono text-slate-200">VTI</code>,{' '}
                <code className="font-mono text-slate-200">BRK.B</code>
              </span>
              <span className="mx-1.5 text-slate-600">·</span>
              <span>
                Major crypto <code className="font-mono text-slate-200">BTC-USD</code>,{' '}
                <code className="font-mono text-slate-200">SOL-USD</code>
              </span>
              <span className="mx-1.5 text-slate-600">·</span>
              <span>
                On-chain{' '}
                <code className="font-mono text-slate-200">base:0x9d0E…d083</code>,{' '}
                <code className="font-mono text-slate-200">eth:0x…</code>,{' '}
                <code className="font-mono text-slate-200">solana:…</code>,{' '}
                <code className="font-mono text-slate-200">robinhood:0x…</code>{' '}
                <span className="text-slate-500">(+ arbitrum, polygon, bsc)</span>
              </span>
              <span className="mx-1.5 text-slate-600">·</span>
              <span>
                Or paste a <span className="text-slate-200">DexScreener</span> /{' '}
                <span className="text-slate-200">GeckoTerminal</span> URL
              </span>
            </div>

            {rows.map((row, idx) => {
              const color = HOLDING_COLORS[idx % HOLDING_COLORS.length];
              const isSub = row.kind === 'portfolio';
              const rowStrategies = row.strategies ?? [];
              const rowStrategyKeys = new Set(rowStrategies.map(strategyKey));
              const isStrategyPickerOpen = expandedStrategyRowId === row.id;
              const rowTargetLabel =
                formatTickerDisplay(normalizeTickerSymbol(row.ticker)) || `row ${idx + 1}`;
              return (
                <div key={row.id} className="space-y-1.5">
                  <div className="grid grid-cols-[1fr_110px_34px] items-center gap-2">
                    <div className="relative flex items-center">
                      <span
                        className="pointer-events-none absolute left-3 z-10 h-2.5 w-2.5 rounded-full"
                        style={{ backgroundColor: color }}
                      />
                      {isSub ? (
                        <select
                          value={row.portfolioKey ?? ''}
                          onChange={(e) => updateRow(row.id, { portfolioKey: e.target.value })}
                          aria-label={`Sub-portfolio ${idx + 1}`}
                          className="w-full rounded-xl border border-sky-500/50 bg-slate-950/90 py-2 pr-3 pl-8 font-mono text-sm font-medium text-sky-200 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                        >
                          <option value="">Select saved portfolio…</option>
                          {availableSubPortfolios.map((p) => {
                            const key = portfolioKey(p);
                            return (
                              <option key={key} value={key}>
                                {p.name}
                              </option>
                            );
                          })}
                        </select>
                      ) : (
                        <TickerAutocomplete
                          value={row.ticker}
                          onChange={(ticker) => updateRow(row.id, { ticker })}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter' && canSave) handleSave();
                          }}
                          placeholder="e.g. VTI, BTC-USD, base:0x… or DexScreener URL"
                          aria-label={`Ticker ${idx + 1}`}
                          className="w-full rounded-xl border border-slate-700/80 bg-slate-950/80 py-2 pr-3 pl-8 font-mono text-sm font-semibold tracking-wider text-slate-100 placeholder:font-sans placeholder:font-normal placeholder:tracking-normal placeholder:normal-case placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                        />
                      )}
                    </div>

                    <div className="relative flex items-center">
                      <input
                        type="number"
                        min="0"
                        max="100"
                        step="any"
                        value={row.weight}
                        onChange={(e) => updateRow(row.id, { weight: e.target.value })}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && canSave) handleSave();
                        }}
                        placeholder="0"
                        aria-label={`Weight ${idx + 1}`}
                        className="tabular-nums w-full rounded-xl border border-slate-700/80 bg-slate-950/80 py-2 pr-7 pl-3 text-right font-mono text-sm font-medium text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                      />
                      <span className="pointer-events-none absolute right-2.5 text-xs font-medium text-slate-500">
                        %
                      </span>
                    </div>

                    <DisabledTooltip
                      reason={rows.length <= 1 ? 'A portfolio must have at least one holding.' : null}
                      align="right"
                    >
                      <button
                        type="button"
                        onClick={() => removeRow(row.id)}
                        disabled={rows.length <= 1}
                        aria-label="Remove ticker"
                        title={
                          rows.length <= 1
                            ? 'A portfolio must have at least one holding.'
                            : 'Remove holding'
                        }
                        className="flex h-9 w-9 items-center justify-center rounded-xl border border-transparent text-slate-500 transition hover:border-rose-500/30 hover:bg-rose-500/10 hover:text-rose-400 disabled:cursor-not-allowed disabled:opacity-30"
                      >
                        <Trash2 className="h-4 w-4" />
                      </button>
                    </DisabledTooltip>
                  </div>

                  {!isSub &&
                    (strategies.length > 0 ||
                      editingSliceStrategies.length > 0 ||
                      rowStrategies.length > 0) && (
                    <div className="pl-3">
                      <div className="flex flex-wrap items-center gap-1.5">
                        {rowStrategies.map((strat) => (
                          <span
                            key={strategyKey(strat)}
                            title={`${rowTargetLabel} slice strategy: ${formatStrategySummary(strat)}`}
                            className="inline-flex items-center gap-1 rounded-full border border-violet-500/45 bg-violet-500/15 px-2 py-0.5 font-mono text-[10px] text-violet-200"
                          >
                            {strat.name}
                            <button
                              type="button"
                              onClick={() => toggleRowStrategy(row.id, strat)}
                              aria-label={`Remove ${strat.name} from ${rowTargetLabel}`}
                              className="rounded-full p-0.5 text-violet-300/70 transition hover:bg-violet-500/30 hover:text-violet-100"
                            >
                              <X className="h-2.5 w-2.5" />
                            </button>
                          </span>
                        ))}
                        <button
                          type="button"
                          aria-expanded={isStrategyPickerOpen}
                          aria-label={`Slice strategies for ${rowTargetLabel}`}
                          onClick={() =>
                            setExpandedStrategyRowId((prev) => (prev === row.id ? null : row.id))
                          }
                          className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium transition ${
                            isStrategyPickerOpen
                              ? 'border-violet-400/60 bg-violet-500/20 text-violet-200'
                              : 'border-dashed border-slate-700/80 text-slate-500 hover:border-violet-500/50 hover:text-violet-300'
                          }`}
                        >
                          <SlidersHorizontal className="h-2.5 w-2.5" />
                          {rowStrategies.length > 0 ? 'Edit slice strategies' : '+ Slice strategy'}
                        </button>
                      </div>

                      {isStrategyPickerOpen && (
                        <div
                          role="group"
                          aria-label={`Strategies for ${rowTargetLabel}`}
                          className="mt-1.5 flex flex-wrap gap-1.5 rounded-xl border border-violet-500/25 bg-slate-950/80 p-2"
                        >
                          {uniqueStrategiesByKey([
                            ...strategies,
                            ...editingSliceStrategies,
                            ...rowStrategies,
                          ]).map((strategy) => {
                            const key = strategyKey(strategy);
                            const selected = rowStrategyKeys.has(key);
                            return (
                              <button
                                key={key}
                                type="button"
                                aria-pressed={selected}
                                onClick={() => toggleRowStrategy(row.id, strategy)}
                                title={formatStrategySummary(strategy)}
                                className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 font-mono text-[10px] transition ${
                                  selected
                                    ? 'border-violet-400/70 bg-violet-500/25 text-violet-100'
                                    : 'border-dashed border-slate-700 bg-slate-900/60 text-slate-400 hover:border-violet-500/50 hover:text-slate-200'
                                }`}
                              >
                                {selected ? (
                                  <Check className="h-2.5 w-2.5 text-violet-300" />
                                ) : (
                                  <Plus className="h-2.5 w-2.5 text-slate-500" />
                                )}
                                {strategy.name}
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}

            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                onClick={addRow}
                className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl border border-dashed border-slate-700/80 bg-slate-950/30 py-2 text-xs font-medium text-slate-400 transition hover:border-emerald-500/50 hover:bg-emerald-500/5 hover:text-emerald-300"
              >
                <Plus className="h-3.5 w-3.5" />
                Add Holding
              </button>
              {availableSubPortfolios.length > 0 && (
                <button
                  type="button"
                  onClick={addSubPortfolioRow}
                  className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-xl border border-dashed border-sky-500/40 bg-sky-500/5 py-2 text-xs font-medium text-sky-300 transition hover:border-sky-400/70 hover:bg-sky-500/10 hover:text-sky-200"
                >
                  <Layers className="h-3.5 w-3.5" />
                  Add Sub-Portfolio
                </button>
              )}
            </div>
          </div>

          {effectiveLeafPreview.length > 0 && (
            <div className="rounded-xl border border-sky-500/25 bg-sky-500/5 px-3 py-2 text-[11px] text-sky-200">
              <span className="font-semibold text-sky-300">Effective mix: </span>
              <span className="font-mono">
                {effectiveLeafPreview
                  .map((a) => `${formatWeightPct(a.weight)} ${formatTickerDisplay(a.ticker)}`)
                  .join(' · ')}
              </span>
            </div>
          )}

          {/* Live 100% Allocation Bar */}
          <div className="rounded-xl border border-slate-800/80 bg-slate-950/60 p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="text-slate-400">Total Allocation</span>
              <span
                className={`tabular-nums font-mono font-semibold ${
                  isSumValid
                    ? 'text-emerald-400'
                    : totalWeight > 100
                      ? 'text-rose-400'
                      : 'text-amber-400'
                }`}
              >
                {totalWeight.toFixed(1)}%
                {isSumValid
                  ? ' ✓'
                  : diffFrom100 > 0
                    ? ` (${diffFrom100.toFixed(1)}% left)`
                    : ` (${Math.abs(diffFrom100).toFixed(1)}% over)`}
              </span>
            </div>

            <div className="mt-2 flex h-2 w-full overflow-hidden rounded-full bg-slate-800">
              {rows.map((row, idx) => {
                const w = parsedWeights[idx];
                if (w <= 0) return null;
                const widthPct = Math.min(100, (w / Math.max(totalWeight, 100)) * 100);
                const label =
                  row.kind === 'portfolio'
                    ? (row.portfolioKey ? portfoliosByKey.get(row.portfolioKey)?.name : undefined) ??
                      'Sub-Portfolio'
                    : formatTickerDisplay(row.ticker) || 'Ticker';
                return (
                  <div
                    key={row.id}
                    style={{
                      width: `${widthPct}%`,
                      backgroundColor: HOLDING_COLORS[idx % HOLDING_COLORS.length],
                    }}
                    title={`${label}: ${w}%`}
                    className="h-full transition-all duration-200 first:rounded-l-full last:rounded-r-full"
                  />
                );
              })}
            </div>

            {hasDuplicateTicker && (
              <p className="mt-2 text-xs text-rose-400">
                Duplicate tickers detected — combine them into one row.
              </p>
            )}
            {!hasDuplicateTicker && hasEmptyTarget && (
              <p className="mt-2 text-xs text-amber-400">
                Select a ticker or sub-portfolio for every row.
              </p>
            )}
          </div>

          {/* Optional Built-in Construction Strategies */}
          <div className="space-y-2 rounded-xl border border-slate-800/80 bg-slate-950/60 p-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <span className="text-[11px] font-semibold tracking-wider text-slate-300 uppercase">
                  Built-in Strategies
                </span>
                <span className="rounded-full bg-slate-800 px-2 py-0.5 font-mono text-[10px] text-slate-400">
                  {nativeStrategies.length > 0 ? `${nativeStrategies.length} native` : 'Optional'}
                </span>
              </div>
              {onManageStrategies && (
                <button
                  type="button"
                  onClick={onManageStrategies}
                  className="text-[11px] font-medium text-sky-400 transition hover:text-sky-300"
                >
                  Manage Strategies →
                </button>
              )}
            </div>
            <p className="text-[11px] text-slate-500">
              Native rules (e.g. Risk Parity, Trend Following, Vol Target) that belong to this
              portfolio&apos;s construction and carry over when nested inside another portfolio.
            </p>
            {availableNativeStrategies.length === 0 ? (
              <p className="text-[11px] text-slate-500 italic">
                No saved strategies yet — create them on the Strategies page first.
              </p>
            ) : (
              <div
                role="group"
                aria-label="Built-in portfolio strategies"
                className="flex flex-wrap gap-1.5 pt-0.5"
              >
                {availableNativeStrategies.map((strategy) => {
                  const key = strategyKey(strategy);
                  const selected = selectedNativeKeys.has(key);
                  return (
                    <button
                      key={key}
                      type="button"
                      aria-pressed={selected}
                      onClick={() => toggleNativeStrategy(strategy)}
                      title={`${selected ? 'Built-in — click to remove' : 'Click to include as built-in strategy'}: ${formatStrategySummary(strategy)}`}
                      className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 font-mono text-[11px] transition ${
                        selected
                          ? 'border-sky-500/70 bg-sky-500/20 text-sky-100 shadow-sm shadow-sky-500/15'
                          : 'border-dashed border-slate-700 bg-slate-900/50 text-slate-400 hover:border-sky-500/50 hover:bg-sky-500/5 hover:text-slate-200'
                      }`}
                    >
                      {selected ? (
                        <Check className="h-3 w-3 text-sky-300" />
                      ) : (
                        <Plus className="h-3 w-3 text-slate-500" />
                      )}
                      {strategy.name}
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <DisabledTooltip reason={saveDisabledReason} block>
            <button
              type="button"
              onClick={handleSave}
              disabled={!canSave}
              className="inline-flex w-full items-center justify-center gap-1.5 rounded-xl bg-emerald-500 px-4 py-2.5 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 disabled:cursor-not-allowed disabled:bg-slate-800 disabled:text-slate-500 disabled:shadow-none"
            >
              <Save className="h-3.5 w-3.5" />
              {editingKey ? 'Update Portfolio' : 'Save Portfolio'}
            </button>
          </DisabledTooltip>
        </div>
      </div>
    </div>
  );
}
