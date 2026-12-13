import { GitBranch, Pencil, Plus, RotateCcw, Save, Trash2, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTickerDisplayLabelsVersion } from '../hooks/useTickerDisplayLabel';
import {
  BUILT_IN_STORED_INDEXES,
  describeSourceProvider,
  formatPriceFeedSummary,
  MAX_PRICE_FEED_FEE_DRAG_BPS,
  resolveEffectivePriceFeeds,
  type PriceFeedEntry,
} from '../lib/domain/priceFeed';
import {
  computePortfolioLeafAllocations,
  portfolioKey,
} from '../lib/strategyStore';
import {
  formatTickerDisplay,
  isValidTickerSymbol,
  normalizeTickerSymbol,
} from '../lib/tickerSymbol';
import type {
  BackfillSource,
  InceptionMode,
  Portfolio,
  PriceFeedRule,
  SpliceBoundary,
} from '../types';
import { formatWeightPct, ISO_DATE_PATTERN } from '../utils';
import { DisabledTooltip } from './DisabledTooltip';
import { TickerAutocomplete } from './TickerAutocomplete';

interface PriceFeedsPageProps {
  priceFeedOverrides: Readonly<Record<string, PriceFeedRule>>;
  isViewingSharedFeeds?: boolean;
  portfolios: readonly Portfolio[];
  onSavePriceFeed: (
    targetSymbol: string,
    rule: PriceFeedRule,
    editingTarget?: string | null
  ) => { ok: true } | { ok: false; error: string };
  onDisableOrDeletePriceFeed: (targetSymbol: string) => void;
  onResetPriceFeed: (targetSymbol: string) => void;
  onResetAllPriceFeeds: () => void;
  onRestoreSavedPriceFeeds?: () => void;
  onSaveSharedPriceFeeds?: () => void;
}

type FeedMode = 'proxy' | 'stitch';
type StitchSourceKind = 'ticker' | 'stored_index' | 'portfolio';
type BoundaryKind = 'live_inception' | 'before_date';

interface PriceFeedFormState {
  editingTarget: string | null;
  targetSymbol: string;
  mode: FeedMode;
  proxySource: string;
  stitchSourceKind: StitchSourceKind;
  stitchTicker: string;
  stitchIndex: string;
  selectedPortfolioKey: string;
  customSyntheticPortfolio: Portfolio | null;
  inceptionMode: InceptionMode;
  label: string;
  feeDragBps: string;
  boundaryKind: BoundaryKind;
  cutoffDate: string;
}

function createInitialFormState(defaultPortfolioKey: string): PriceFeedFormState {
  return {
    editingTarget: null,
    targetSymbol: '',
    mode: 'stitch',
    proxySource: '',
    stitchSourceKind: 'ticker',
    stitchTicker: '',
    stitchIndex: BUILT_IN_STORED_INDEXES[0]?.symbol ?? 'IDX-MARNX',
    selectedPortfolioKey: defaultPortfolioKey,
    customSyntheticPortfolio: null,
    inceptionMode: 'common_start',
    label: '',
    feeDragBps: '0',
    boundaryKind: 'live_inception',
    cutoffDate: '',
  };
}

function statusBadgeStyle(status: PriceFeedEntry['status']): string {
  switch (status) {
    case 'custom':
      return 'border-emerald-500/40 bg-emerald-500/15 text-emerald-300';
    case 'modified':
      return 'border-amber-500/40 bg-amber-500/15 text-amber-300';
    case 'disabled':
      return 'border-slate-700 bg-slate-800/80 text-slate-400';
    case 'default':
      return 'border-sky-500/35 bg-sky-500/10 text-sky-300';
  }
}

function statusBadgeLabel(status: PriceFeedEntry['status']): string {
  switch (status) {
    case 'custom':
      return 'Custom';
    case 'modified':
      return 'Modified';
    case 'disabled':
      return 'Disabled';
    case 'default':
      return 'Built-in';
  }
}

export function PriceFeedsPage({
  priceFeedOverrides,
  isViewingSharedFeeds = false,
  portfolios,
  onSavePriceFeed,
  onDisableOrDeletePriceFeed,
  onResetPriceFeed,
  onResetAllPriceFeeds,
  onRestoreSavedPriceFeeds,
  onSaveSharedPriceFeeds,
}: PriceFeedsPageProps) {
  useTickerDisplayLabelsVersion();

  const defaultPortfolioKey = portfolios[0] ? portfolioKey(portfolios[0]) : '';
  const [form, setForm] = useState<PriceFeedFormState>(() =>
    createInitialFormState(defaultPortfolioKey)
  );
  const [saveError, setSaveError] = useState<string | null>(null);

  const entries = useMemo(
    () => resolveEffectivePriceFeeds(priceFeedOverrides),
    [priceFeedOverrides]
  );
  const overrideCount = Object.keys(priceFeedOverrides).length;

  const syntheticPortfolioOptions = useMemo(() => {
    const byKey = new Map<string, Portfolio>();
    if (form.customSyntheticPortfolio) {
      byKey.set(portfolioKey(form.customSyntheticPortfolio), form.customSyntheticPortfolio);
    }
    for (const portfolio of portfolios) {
      const key = portfolioKey(portfolio);
      if (!byKey.has(key)) {
        byKey.set(key, portfolio);
      }
    }
    return Array.from(byKey.entries()).map(([key, portfolio]) => ({ key, portfolio }));
  }, [portfolios, form.customSyntheticPortfolio]);

  const resolvedSyntheticPortfolio = useMemo(() => {
    const match = syntheticPortfolioOptions.find((opt) => opt.key === form.selectedPortfolioKey);
    return match?.portfolio ?? syntheticPortfolioOptions[0]?.portfolio ?? null;
  }, [syntheticPortfolioOptions, form.selectedPortfolioKey]);

  const selectedIndexInfo = useMemo(
    () => BUILT_IN_STORED_INDEXES.find((idx) => idx.symbol === form.stitchIndex),
    [form.stitchIndex]
  );

  const resetForm = () => {
    setForm(createInitialFormState(defaultPortfolioKey));
    setSaveError(null);
  };

  const loadForEdit = (entry: PriceFeedEntry) => {
    setSaveError(null);
    const editableRule =
      entry.rule.kind === 'direct' && entry.defaultRule ? entry.defaultRule : entry.rule;

    if (editableRule.kind === 'proxy') {
      setForm({
        ...createInitialFormState(defaultPortfolioKey),
        editingTarget: entry.ticker,
        targetSymbol: entry.ticker,
        mode: 'proxy',
        proxySource: editableRule.source_symbol,
        label: editableRule.label ?? '',
      });
      return;
    }

    if (editableRule.kind === 'stitch') {
      const boundaryKind: BoundaryKind =
        editableRule.boundary.kind === 'before_date' ? 'before_date' : 'live_inception';
      const cutoffDate =
        editableRule.boundary.kind === 'before_date' ? editableRule.boundary.date : '';

      if (editableRule.source.kind === 'ticker') {
        setForm({
          ...createInitialFormState(defaultPortfolioKey),
          editingTarget: entry.ticker,
          targetSymbol: entry.ticker,
          mode: 'stitch',
          stitchSourceKind: 'ticker',
          stitchTicker: editableRule.source.symbol,
          label: editableRule.label,
          feeDragBps: String(editableRule.fee_drag_bps),
          boundaryKind,
          cutoffDate,
        });
        return;
      }

      if (editableRule.source.kind === 'stored_index') {
        setForm({
          ...createInitialFormState(defaultPortfolioKey),
          editingTarget: entry.ticker,
          targetSymbol: entry.ticker,
          mode: 'stitch',
          stitchSourceKind: 'stored_index',
          stitchIndex: editableRule.source.symbol,
          label: editableRule.label,
          feeDragBps: String(editableRule.fee_drag_bps),
          boundaryKind,
          cutoffDate,
        });
        return;
      }

      const synthPortfolio = editableRule.source.portfolio;
      const synthKey = portfolioKey(synthPortfolio);
      setForm({
        ...createInitialFormState(defaultPortfolioKey),
        editingTarget: entry.ticker,
        targetSymbol: entry.ticker,
        mode: 'stitch',
        stitchSourceKind: 'portfolio',
        selectedPortfolioKey: synthKey,
        customSyntheticPortfolio: synthPortfolio,
        inceptionMode: editableRule.source.inception_mode ?? 'common_start',
        label: editableRule.label,
        feeDragBps: String(editableRule.fee_drag_bps),
        boundaryKind,
        cutoffDate,
      });
      return;
    }

    setForm({
      ...createInitialFormState(defaultPortfolioKey),
      editingTarget: entry.ticker,
      targetSymbol: entry.ticker,
    });
  };

  const parsedFeeBps = form.feeDragBps.trim() === '' ? 0 : parseFloat(form.feeDragBps);
  const feeBpsValid =
    Number.isFinite(parsedFeeBps) &&
    parsedFeeBps >= -MAX_PRICE_FEED_FEE_DRAG_BPS &&
    parsedFeeBps <= MAX_PRICE_FEED_FEE_DRAG_BPS;

  const targetValid = isValidTickerSymbol(form.targetSymbol);
  const sourceDisabledReason = (() => {
    if (!targetValid) {
      return 'Enter a valid target ticker (e.g. GLDM, IBIT, base:0x…, or dl:coingecko:…).';
    }
    if (form.mode === 'proxy') {
      if (!isValidTickerSymbol(form.proxySource)) {
        return 'Enter a valid proxy source ticker or DefiLlama ID (e.g. GLD, BTC-USD, dl:coingecko:bitcoin).';
      }
      if (normalizeTickerSymbol(form.proxySource) === normalizeTickerSymbol(form.targetSymbol)) {
        return 'Proxy source ticker must differ from the target ticker.';
      }
      return null;
    }
    if (!feeBpsValid) {
      return `Annual fee drag must be between -${MAX_PRICE_FEED_FEE_DRAG_BPS} and ${MAX_PRICE_FEED_FEE_DRAG_BPS} bps.`;
    }
    if (form.boundaryKind === 'before_date' && !ISO_DATE_PATTERN.test(form.cutoffDate.trim())) {
      return 'Enter a valid splice cutoff date in YYYY-MM-DD format.';
    }
    if (form.stitchSourceKind === 'ticker') {
      if (!isValidTickerSymbol(form.stitchTicker)) {
        return 'Enter a valid backfill ticker or DefiLlama ID (e.g. GLD, BTC-USD, dl:coingecko:bitcoin).';
      }
      if (normalizeTickerSymbol(form.stitchTicker) === normalizeTickerSymbol(form.targetSymbol)) {
        return 'Backfill source ticker must differ from the target ticker.';
      }
    } else if (form.stitchSourceKind === 'portfolio' && !resolvedSyntheticPortfolio) {
      return 'Create a saved portfolio on the Portfolios page first to use as a synthetic backfill.';
    }
    return null;
  })();

  const canSave = sourceDisabledReason === null;

  const handleSave = () => {
    if (!canSave) return;
    const target = normalizeTickerSymbol(form.targetSymbol);

    let rule: PriceFeedRule;
    if (form.mode === 'proxy') {
      const sourceSym = normalizeTickerSymbol(form.proxySource);
      const customLabel = form.label.trim();
      rule = {
        kind: 'proxy',
        source_symbol: sourceSym,
        ...(customLabel && customLabel !== sourceSym ? { label: customLabel } : {}),
      };
    } else {
      let source: BackfillSource;
      let defaultLabel: string;
      if (form.stitchSourceKind === 'ticker') {
        const sym = normalizeTickerSymbol(form.stitchTicker);
        source = { kind: 'ticker', symbol: sym };
        defaultLabel = formatTickerDisplay(sym);
      } else if (form.stitchSourceKind === 'stored_index') {
        source = { kind: 'stored_index', symbol: form.stitchIndex };
        defaultLabel = selectedIndexInfo?.label ?? form.stitchIndex;
      } else {
        if (!resolvedSyntheticPortfolio) return;
        source = {
          kind: 'portfolio',
          portfolio: resolvedSyntheticPortfolio,
          ...(form.inceptionMode === 'available_slices'
            ? { inception_mode: 'available_slices' }
            : {}),
        };
        defaultLabel = resolvedSyntheticPortfolio.name;
      }

      const boundary: SpliceBoundary =
        form.boundaryKind === 'before_date'
          ? { kind: 'before_date', date: form.cutoffDate.trim() }
          : { kind: 'live_inception' };

      rule = {
        kind: 'stitch',
        source,
        label: form.label.trim() || defaultLabel,
        fee_drag_bps: parsedFeeBps,
        boundary,
      };
    }

    const outcome = onSavePriceFeed(target, rule, form.editingTarget);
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
            Price Feeds
          </h2>
          <p className="mt-0.5 text-xs text-slate-400">
            Extend or override ticker price histories with full-history proxies, pre-inception
            market/DefiLlama/index stitches, or synthetic leveraged portfolios. Raw feeds stay
            stored separately and stitch dynamically on every backtest.
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {overrideCount > 0 && (
            <button
              type="button"
              onClick={() => {
                onResetAllPriceFeeds();
                resetForm();
              }}
              className="inline-flex cursor-pointer items-center gap-1.5 rounded-xl border border-slate-700/80 bg-slate-800/70 px-3 py-2 text-xs font-semibold text-slate-200 transition hover:border-slate-600 hover:bg-slate-800 hover:text-white"
            >
              <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
              Reset Defaults
            </button>
          )}
          <button
            type="button"
            onClick={resetForm}
            className="inline-flex cursor-pointer items-center gap-1.5 rounded-xl bg-emerald-500 px-3.5 py-2 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99]"
          >
            <Plus className="h-4 w-4 stroke-[2.5]" aria-hidden="true" />
            Add Price Feed
          </button>
        </div>
      </div>

      {isViewingSharedFeeds && (
        <div
          role="status"
          className="mb-5 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-amber-500/40 bg-amber-500/10 px-4 py-3 text-xs text-amber-100"
        >
          <p className="min-w-0 flex-1">
            Viewing price feeds from a shared link — changes stay scoped to this tab and your
            saved local feeds are unchanged.
          </p>
          <div className="flex shrink-0 items-center gap-2">
            {onRestoreSavedPriceFeeds && (
              <button
                type="button"
                onClick={() => {
                  onRestoreSavedPriceFeeds();
                  resetForm();
                }}
                className="cursor-pointer rounded-lg border border-amber-400/50 bg-slate-900/80 px-2.5 py-1.5 text-[11px] font-semibold text-amber-100 transition hover:bg-slate-800"
              >
                Restore Saved Feeds
              </button>
            )}
            {onSaveSharedPriceFeeds && (
              <button
                type="button"
                onClick={onSaveSharedPriceFeeds}
                className="cursor-pointer rounded-lg bg-amber-400 px-2.5 py-1.5 text-[11px] font-semibold text-slate-950 transition hover:bg-amber-300"
              >
                Save to My Library
              </button>
            )}
          </div>
        </div>
      )}

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]">
        {/* Left: Configured Price Feeds List */}
        <div className="min-w-0 space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
              Configured Feeds ({entries.length})
            </h3>
            <span className="shrink-0 text-[11px] text-slate-500">
              {overrideCount > 0 ? `${overrideCount} custom override${overrideCount === 1 ? '' : 's'}` : 'Built-in catalog'}
            </span>
          </div>

          <div className="space-y-2">
            {entries.map((entry) => {
              const displayTicker = formatTickerDisplay(entry.ticker);
              const isEditing = form.editingTarget === entry.ticker;
              const isDefaultEntry = Boolean(entry.defaultRule);
              const modeLabel =
                entry.rule.kind === 'proxy'
                  ? 'Full Proxy'
                  : entry.rule.kind === 'stitch'
                    ? 'Pre-Inception Stitch'
                    : 'Live Only';

              const sourceKindBadge = (() => {
                if (entry.rule.kind === 'proxy') {
                  return describeSourceProvider(entry.rule.source_symbol);
                }
                if (entry.rule.kind === 'stitch') {
                  if (entry.rule.source.kind === 'ticker') {
                    return describeSourceProvider(entry.rule.source.symbol);
                  }
                  if (entry.rule.source.kind === 'stored_index') {
                    return 'Stored Index';
                  }
                  return 'Synthetic Portfolio';
                }
                return null;
              })();

              return (
                <div
                  key={entry.ticker}
                  className={`flex items-start justify-between gap-2 rounded-xl border px-3 py-2.5 transition ${
                    isEditing
                      ? 'border-emerald-500/60 bg-emerald-500/10'
                      : entry.status === 'disabled'
                        ? 'border-slate-800/60 bg-slate-900/35 opacity-75'
                        : 'border-slate-800/90 bg-slate-900/70'
                  }`}
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-mono text-xs font-semibold text-slate-100">
                        {displayTicker}
                      </span>
                      <span
                        className={`rounded-full border px-1.5 py-0.5 font-mono text-[10px] font-medium ${statusBadgeStyle(entry.status)}`}
                      >
                        {statusBadgeLabel(entry.status)}
                      </span>
                      <span className="rounded-full bg-slate-800 px-1.5 py-0.5 font-mono text-[10px] text-slate-300">
                        {modeLabel}
                      </span>
                      {sourceKindBadge && (
                        <span className="rounded-full border border-violet-500/30 bg-violet-500/10 px-1.5 py-0.5 font-mono text-[10px] text-violet-200">
                          {sourceKindBadge}
                        </span>
                      )}
                    </div>
                    <div className="mt-1 break-words font-mono text-[11px] leading-relaxed text-slate-400">
                      {formatPriceFeedSummary(entry.rule)}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    <button
                      type="button"
                      onClick={() => loadForEdit(entry)}
                      aria-label={`Edit price feed ${entry.ticker}`}
                      title={`Edit ${entry.ticker} price feed`}
                      className="rounded-lg p-1.5 text-slate-400 transition hover:bg-slate-800 hover:text-slate-100"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                    </button>
                    {isDefaultEntry && (entry.status === 'modified' || entry.status === 'disabled') && (
                      <button
                        type="button"
                        onClick={() => {
                          if (isEditing) resetForm();
                          onResetPriceFeed(entry.ticker);
                        }}
                        aria-label={`Reset ${entry.ticker} to default`}
                        title={`Restore built-in default for ${entry.ticker}`}
                        className="rounded-lg p-1.5 text-amber-400 transition hover:bg-amber-500/15 hover:text-amber-200"
                      >
                        <RotateCcw className="h-3.5 w-3.5" />
                      </button>
                    )}
                    {entry.status !== 'disabled' && (
                      <button
                        type="button"
                        onClick={() => {
                          if (isEditing) resetForm();
                          onDisableOrDeletePriceFeed(entry.ticker);
                        }}
                        aria-label={
                          isDefaultEntry
                            ? `Disable default price feed ${entry.ticker}`
                            : `Delete price feed ${entry.ticker}`
                        }
                        title={
                          isDefaultEntry
                            ? `Disable built-in rule for ${entry.ticker} (use raw live feed)`
                            : `Delete custom rule for ${entry.ticker}`
                        }
                        className="rounded-lg p-1.5 text-slate-500 transition hover:bg-rose-500/15 hover:text-rose-300"
                      >
                        {isDefaultEntry ? (
                          <X className="h-3.5 w-3.5" />
                        ) : (
                          <Trash2 className="h-3.5 w-3.5" />
                        )}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        {/* Right: Create / Edit Price Feed Form */}
        <div className="min-w-0 space-y-4 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="flex items-center justify-between gap-2">
            <h3 className="inline-flex items-center gap-1.5 text-xs font-semibold tracking-wider text-slate-200 uppercase">
              <GitBranch className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
              {form.editingTarget ? `Edit Price Feed (${form.editingTarget})` : 'Add Price Feed'}
            </h3>
            {form.editingTarget && (
              <button
                type="button"
                onClick={resetForm}
                aria-label="Cancel editing price feed"
                title="Cancel edit"
                className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-slate-700/80 bg-slate-900/80 text-slate-300 transition hover:border-slate-500 hover:bg-slate-800 hover:text-white"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            )}
          </div>

          <div>
            <label
              htmlFor="price-feed-target-input"
              className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
            >
              Target Ticker
            </label>
            <div className="mt-1.5">
              <TickerAutocomplete
                id="price-feed-target-input"
                value={form.targetSymbol}
                onChange={(targetSymbol) => {
                  setForm((prev) => ({ ...prev, targetSymbol }));
                  setSaveError(null);
                }}
                placeholder="e.g. GLDM, IBIT, AVUV, base:0x… or dl:coingecko:…"
                aria-label="Target ticker"
                className="w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 font-mono text-sm font-semibold text-slate-100 placeholder:font-sans placeholder:font-normal placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
              />
            </div>
          </div>

          <div>
            <span className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase">
              Extension Mode
            </span>
            <div
              role="group"
              aria-label="Extension mode"
              className="mt-1.5 grid grid-cols-2 gap-2"
            >
              <button
                type="button"
                aria-pressed={form.mode === 'stitch'}
                onClick={() => {
                  setForm((prev) => ({ ...prev, mode: 'stitch' }));
                  setSaveError(null);
                }}
                className={`rounded-xl border px-3 py-2 text-left transition ${
                  form.mode === 'stitch'
                    ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-100'
                    : 'border-slate-800 bg-slate-950/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                }`}
              >
                <div className="text-xs font-semibold">Pre-Inception Stitch</div>
                <div className="mt-0.5 text-[10px] text-slate-400">
                  Keep live bars &amp; prepend older history
                </div>
              </button>
              <button
                type="button"
                aria-pressed={form.mode === 'proxy'}
                onClick={() => {
                  setForm((prev) => ({ ...prev, mode: 'proxy' }));
                  setSaveError(null);
                }}
                className={`rounded-xl border px-3 py-2 text-left transition ${
                  form.mode === 'proxy'
                    ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-100'
                    : 'border-slate-800 bg-slate-950/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                }`}
              >
                <div className="text-xs font-semibold">Full History Proxy</div>
                <div className="mt-0.5 text-[10px] text-slate-400">
                  Replace entire series with another feed
                </div>
              </button>
            </div>
          </div>

          {form.mode === 'proxy' ? (
            <div className="space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/60 p-3">
              <div>
                <label
                  htmlFor="price-feed-proxy-source"
                  className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                >
                  Proxy Source Feed
                </label>
                <div className="mt-1.5">
                  <TickerAutocomplete
                    id="price-feed-proxy-source"
                    value={form.proxySource}
                    onChange={(proxySource) => {
                      setForm((prev) => ({ ...prev, proxySource }));
                      setSaveError(null);
                    }}
                    placeholder="e.g. GLD, BTC-USD, dl:coingecko:bitcoin, or base:0x…"
                    aria-label="Proxy source feed"
                    className="w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 font-mono text-sm font-semibold text-slate-100 placeholder:font-sans placeholder:font-normal placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                  />
                </div>
                <p className="mt-1 px-1 text-[11px] text-slate-500">
                  Accepts Yahoo tickers (<code className="font-mono text-slate-300">GLD</code>,{' '}
                  <code className="font-mono text-slate-300">BTC-USD</code>), DefiLlama CoinGecko
                  IDs (<code className="font-mono text-slate-300">dl:coingecko:bitcoin</code>), or
                  on-chain DEX addresses.
                </p>
              </div>
              <div>
                <label
                  htmlFor="price-feed-label-input"
                  className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                >
                  Display Label (Optional)
                </label>
                <input
                  id="price-feed-label-input"
                  type="text"
                  maxLength={80}
                  value={form.label}
                  onChange={(e) => setForm((prev) => ({ ...prev, label: e.target.value }))}
                  placeholder="Defaults to source symbol"
                  className="mt-1.5 w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                />
              </div>
            </div>
          ) : (
            <div className="space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/60 p-3">
              <div>
                <span className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase">
                  Backfill Source
                </span>
                <div
                  role="group"
                  aria-label="Backfill source type"
                  className="mt-1.5 grid grid-cols-3 gap-1.5"
                >
                  {(
                    [
                      ['ticker', 'Ticker / DefiLlama'],
                      ['stored_index', 'Stored Index'],
                      ['portfolio', 'Synthetic Portfolio'],
                    ] as const
                  ).map(([kind, label]) => (
                    <button
                      key={kind}
                      type="button"
                      aria-pressed={form.stitchSourceKind === kind}
                      onClick={() => {
                        setForm((prev) => ({ ...prev, stitchSourceKind: kind }));
                        setSaveError(null);
                      }}
                      className={`rounded-lg border px-2 py-1.5 text-[11px] font-semibold transition ${
                        form.stitchSourceKind === kind
                          ? 'border-sky-500/60 bg-sky-500/15 text-sky-100'
                          : 'border-slate-800 bg-slate-900/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                      }`}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              </div>

              {form.stitchSourceKind === 'ticker' && (
                <div>
                  <label
                    htmlFor="price-feed-stitch-ticker"
                    className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                  >
                    Backfill Ticker / DefiLlama ID
                  </label>
                  <div className="mt-1.5">
                    <TickerAutocomplete
                      id="price-feed-stitch-ticker"
                      value={form.stitchTicker}
                      onChange={(stitchTicker) => {
                        setForm((prev) => ({ ...prev, stitchTicker }));
                        setSaveError(null);
                      }}
                      placeholder="e.g. GLD, BTC-USD, dl:coingecko:bitcoin, or base:0x…"
                      aria-label="Backfill ticker or DefiLlama ID"
                      className="w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 font-mono text-sm font-semibold text-slate-100 placeholder:font-sans placeholder:font-normal placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                    />
                  </div>
                </div>
              )}

              {form.stitchSourceKind === 'stored_index' && (
                <div>
                  <label
                    htmlFor="price-feed-stitch-index"
                    className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                  >
                    Cached Historical Index
                  </label>
                  <select
                    id="price-feed-stitch-index"
                    value={form.stitchIndex}
                    onChange={(e) => {
                      const nextIdx = e.target.value;
                      const info = BUILT_IN_STORED_INDEXES.find((item) => item.symbol === nextIdx);
                      setForm((prev) => ({
                        ...prev,
                        stitchIndex: nextIdx,
                        label: info?.label ?? prev.label,
                      }));
                      setSaveError(null);
                    }}
                    className="mt-1.5 w-full rounded-xl border border-slate-700/80 bg-slate-950/90 px-3 py-2 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                  >
                    {BUILT_IN_STORED_INDEXES.map((idx) => (
                      <option key={idx.symbol} value={idx.symbol}>
                        {idx.label} ({idx.symbol})
                      </option>
                    ))}
                  </select>
                  {selectedIndexInfo && (
                    <p className="mt-1 px-1 text-[11px] text-slate-500">
                      {selectedIndexInfo.description}
                    </p>
                  )}
                </div>
              )}

              {form.stitchSourceKind === 'portfolio' && (
                <div>
                  <label
                    htmlFor="price-feed-stitch-portfolio"
                    className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                  >
                    Synthetic Portfolio Recipe
                  </label>
                  {syntheticPortfolioOptions.length === 0 ? (
                    <p className="mt-1.5 rounded-lg border border-dashed border-slate-800 px-3 py-2 text-xs text-slate-500">
                      No saved portfolios available yet — create a portfolio on the Portfolios page
                      first.
                    </p>
                  ) : (
                    <>
                      <select
                        id="price-feed-stitch-portfolio"
                        value={
                          resolvedSyntheticPortfolio
                            ? portfolioKey(resolvedSyntheticPortfolio)
                            : ''
                        }
                        onChange={(e) => {
                          const nextKey = e.target.value;
                          const matched = syntheticPortfolioOptions.find(
                            (opt) => opt.key === nextKey
                          );
                          setForm((prev) => ({
                            ...prev,
                            selectedPortfolioKey: nextKey,
                            label: matched?.portfolio.name ?? prev.label,
                          }));
                          setSaveError(null);
                        }}
                        className="mt-1.5 w-full rounded-xl border border-slate-700/80 bg-slate-950/90 px-3 py-2 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                      >
                        {syntheticPortfolioOptions.map(({ key, portfolio }) => (
                          <option key={key} value={key}>
                            {portfolio.name}
                          </option>
                        ))}
                      </select>
                      {resolvedSyntheticPortfolio && (
                        <div className="mt-1.5 rounded-lg border border-slate-800/80 bg-slate-900/60 px-2.5 py-2 font-mono text-[11px] text-slate-400">
                          <div>
                            {computePortfolioLeafAllocations(resolvedSyntheticPortfolio)
                              .map(
                                (a) => `${formatWeightPct(a.weight)} ${formatTickerDisplay(a.ticker)}`
                              )
                              .join(' · ')}
                          </div>
                          {(resolvedSyntheticPortfolio.strategies?.length ?? 0) > 0 && (
                            <div className="mt-1 text-[10px] text-sky-300">
                              Strategies:{' '}
                              {resolvedSyntheticPortfolio.strategies!.map((s) => s.name).join(', ')}
                            </div>
                          )}
                        </div>
                      )}
                      <div className="mt-2.5">
                        <span className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase">
                          Holding Inception Mode
                        </span>
                        <div
                          role="group"
                          aria-label="Holding inception mode"
                          className="mt-1.5 flex flex-wrap gap-2"
                        >
                          <button
                            type="button"
                            aria-pressed={form.inceptionMode === 'common_start'}
                            onClick={() =>
                              setForm((prev) => ({ ...prev, inceptionMode: 'common_start' }))
                            }
                            className={`rounded-lg border px-2.5 py-1.5 text-[11px] font-semibold transition ${
                              form.inceptionMode === 'common_start'
                                ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-200'
                                : 'border-slate-800 bg-slate-900/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                            }`}
                          >
                            Common Start
                          </button>
                          <button
                            type="button"
                            aria-pressed={form.inceptionMode === 'available_slices'}
                            onClick={() =>
                              setForm((prev) => ({ ...prev, inceptionMode: 'available_slices' }))
                            }
                            className={`rounded-lg border px-2.5 py-1.5 text-[11px] font-semibold transition ${
                              form.inceptionMode === 'available_slices'
                                ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-200'
                                : 'border-slate-800 bg-slate-900/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                            }`}
                          >
                            Available Slices (Staggered)
                          </button>
                        </div>
                      </div>
                    </>
                  )}
                </div>
              )}

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  <label
                    htmlFor="price-feed-label-input"
                    className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                  >
                    Display Label
                  </label>
                  <input
                    id="price-feed-label-input"
                    type="text"
                    maxLength={80}
                    value={form.label}
                    onChange={(e) => setForm((prev) => ({ ...prev, label: e.target.value }))}
                    placeholder="e.g. GLD, SG CTA, 90% SPY + 90% GLD"
                    className="mt-1.5 w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                  />
                </div>
                <div>
                  <label
                    htmlFor="price-feed-fee-bps"
                    className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase"
                  >
                    Annual Fee Drag (bps)
                  </label>
                  <input
                    id="price-feed-fee-bps"
                    type="number"
                    min={-MAX_PRICE_FEED_FEE_DRAG_BPS}
                    max={MAX_PRICE_FEED_FEE_DRAG_BPS}
                    step="any"
                    value={form.feeDragBps}
                    onChange={(e) => {
                      setForm((prev) => ({ ...prev, feeDragBps: e.target.value }));
                      setSaveError(null);
                    }}
                    placeholder="0"
                    className="tabular-nums mt-1.5 w-full rounded-xl border border-slate-700/80 bg-slate-950/80 px-3 py-2 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                  />
                  <p className="mt-1 px-1 text-[10px] text-slate-500">
                    Positive deducts ETF drag; negative adds back fee savings (e.g. -75).
                  </p>
                </div>
              </div>

              <div>
                <span className="block px-1 text-[11px] font-medium tracking-wider text-slate-500 uppercase">
                  Backfill Cutoff
                </span>
                <div className="mt-1.5 flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    aria-pressed={form.boundaryKind === 'live_inception'}
                    onClick={() =>
                      setForm((prev) => ({ ...prev, boundaryKind: 'live_inception' }))
                    }
                    className={`rounded-lg border px-2.5 py-1.5 text-[11px] font-semibold transition ${
                      form.boundaryKind === 'live_inception'
                        ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-200'
                        : 'border-slate-800 bg-slate-900/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                    }`}
                  >
                    At Ticker Launch (Auto)
                  </button>
                  <button
                    type="button"
                    aria-pressed={form.boundaryKind === 'before_date'}
                    onClick={() => setForm((prev) => ({ ...prev, boundaryKind: 'before_date' }))}
                    className={`rounded-lg border px-2.5 py-1.5 text-[11px] font-semibold transition ${
                      form.boundaryKind === 'before_date'
                        ? 'border-emerald-500/60 bg-emerald-500/15 text-emerald-200'
                        : 'border-slate-800 bg-slate-900/60 text-slate-400 hover:border-slate-700 hover:text-slate-200'
                    }`}
                  >
                    Custom Date
                  </button>
                  {form.boundaryKind === 'before_date' && (
                    <input
                      type="date"
                      aria-label="Splice cutoff date"
                      value={form.cutoffDate}
                      onChange={(e) => {
                        setForm((prev) => ({ ...prev, cutoffDate: e.target.value }));
                        setSaveError(null);
                      }}
                      className="rounded-lg border border-slate-700/80 bg-slate-950/80 px-2.5 py-1 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                    />
                  )}
                </div>
                <p className="mt-1 px-1 text-[11px] text-slate-500">
                  Uses backfill strictly before this date, then switches to live ticker prices.
                </p>
              </div>
            </div>
          )}

          {saveError && (
            <p role="alert" className="px-1 text-xs text-rose-400">
              {saveError}
            </p>
          )}

          <DisabledTooltip reason={sourceDisabledReason} block>
            <button
              type="button"
              onClick={handleSave}
              disabled={!canSave}
              className="inline-flex w-full items-center justify-center gap-1.5 rounded-xl bg-emerald-500 px-4 py-2.5 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 disabled:cursor-not-allowed disabled:bg-slate-800 disabled:text-slate-500 disabled:shadow-none"
            >
              <Save className="h-3.5 w-3.5" />
              {form.editingTarget ? 'Update Price Feed' : 'Save Price Feed'}
            </button>
          </DisabledTooltip>
        </div>
      </div>
    </div>
  );
}
