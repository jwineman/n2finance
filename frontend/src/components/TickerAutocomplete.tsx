import { type KeyboardEvent, useEffect, useId, useState } from 'react';
import { searchTickers } from '../lib/tickerSearchApi';
import {
  formatTickerDisplay,
  hasRememberedTickerDisplayLabel,
  normalizeTickerInputOnChange,
  parseOnChainTickerInput,
  rememberTickerDisplayLabel,
} from '../lib/tickerSymbol';
import type { SearchAssetKind, TickerSearchResult } from '../types';

const MAX_SEARCH_QUERY_LEN = 64;
const DEFAULT_DEBOUNCE_MS = 250;

const ASSET_KIND_BADGE: Record<SearchAssetKind, { label: string; className: string }> = {
  etf: { label: 'ETF', className: 'border-emerald-500/30 bg-emerald-500/15 text-emerald-300' },
  equity: { label: 'Stock', className: 'border-sky-500/30 bg-sky-500/15 text-sky-300' },
  mutual_fund: { label: 'Fund', className: 'border-indigo-500/30 bg-indigo-500/15 text-indigo-300' },
  index: { label: 'Index', className: 'border-violet-500/30 bg-violet-500/15 text-violet-300' },
  crypto: { label: 'Crypto', className: 'border-amber-500/30 bg-amber-500/15 text-amber-300' },
  on_chain: { label: 'On-Chain', className: 'border-cyan-500/30 bg-cyan-500/15 text-cyan-300' },
};

function shouldSearchTickerQuery(raw: string): boolean {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_SEARCH_QUERY_LEN) return false;
  if (/^https?:\/\//i.test(trimmed)) return false;
  if (parseOnChainTickerInput(trimmed) !== null) return false;
  return true;
}

function formatLiquidityUsd(usd: number | undefined): string | null {
  if (usd === undefined || !Number.isFinite(usd) || usd <= 0) return null;
  if (usd >= 1_000_000_000) return `$${(usd / 1_000_000_000).toFixed(1)}B liq`;
  if (usd >= 1_000_000) return `$${(usd / 1_000_000).toFixed(1)}M liq`;
  if (usd >= 1_000) return `$${Math.round(usd / 1_000)}K liq`;
  return `$${Math.round(usd)} liq`;
}

export interface TickerAutocompleteProps {
  id?: string;
  value: string;
  onChange: (nextValue: string) => void;
  /** Optional transform applied to user typing before invoking `onChange`. Defaults to `normalizeTickerInputOnChange`. */
  transformInput?: (raw: string) => string;
  onKeyDown?: (e: KeyboardEvent<HTMLInputElement>) => void;
  placeholder?: string;
  required?: boolean;
  disabled?: boolean;
  'aria-label'?: string;
  'aria-invalid'?: boolean;
  className?: string;
  /** Horizontal alignment of the suggestion popover relative to the input. */
  dropdownAlign?: 'left' | 'right';
  /** Optional search function override (primarily for tests). */
  searchFn?: (query: string, signal?: AbortSignal) => Promise<TickerSearchResult[]>;
  /** Debounce delay in milliseconds before querying. */
  debounceMs?: number;
}

export function TickerAutocomplete({
  id,
  value,
  onChange,
  transformInput = normalizeTickerInputOnChange,
  onKeyDown,
  placeholder,
  required,
  disabled,
  'aria-label': ariaLabel,
  'aria-invalid': ariaInvalid,
  className,
  dropdownAlign = 'left',
  searchFn = searchTickers,
  debounceMs = DEFAULT_DEBOUNCE_MS,
}: TickerAutocompleteProps) {
  const listboxId = useId();
  const [isOpen, setIsOpen] = useState(false);
  const [isEditing, setIsEditing] = useState(false);
  const [loading, setLoading] = useState(false);
  const [results, setResults] = useState<TickerSearchResult[]>([]);
  const [searchedQuery, setSearchedQuery] = useState<string | null>(null);
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const [resolvedLabel, setResolvedLabel] = useState<{ canonical: string; display: string } | null>(
    null
  );

  const parsedOnChain = parseOnChainTickerInput(value);
  const needsOnChainLabelResolve =
    !disabled &&
    !isEditing &&
    parsedOnChain !== null &&
    !hasRememberedTickerDisplayLabel(parsedOnChain.canonical);
  const onChainCanonical = parsedOnChain?.canonical ?? null;
  const onChainAddress = parsedOnChain?.address ?? null;

  useEffect(() => {
    if (!needsOnChainLabelResolve || !onChainCanonical || !onChainAddress) return;
    const controller = new AbortController();
    searchFn(onChainAddress, controller.signal)
      .then((hits) => {
        if (controller.signal.aborted || hits.length === 0) return;
        const match =
          hits.find((h) => h.symbol.toLowerCase() === onChainCanonical.toLowerCase()) ?? hits[0];
        if (match?.display) {
          rememberTickerDisplayLabel(onChainCanonical, match.display);
          setResolvedLabel({ canonical: onChainCanonical, display: match.display });
        }
      })
      .catch(() => {
        // Ignore background label lookup failures; keep shortened chain:0x… fallback
      });
    return () => controller.abort();
  }, [needsOnChainLabelResolve, onChainCanonical, onChainAddress, searchFn]);

  const displayedValue = isEditing
    ? value
    : onChainCanonical && resolvedLabel?.canonical === onChainCanonical
      ? resolvedLabel.display
      : formatTickerDisplay(value);
  const trimmedQuery = value.trim();
  const canSearch = !disabled && isOpen && shouldSearchTickerQuery(trimmedQuery);

  useEffect(() => {
    if (!canSearch) return;

    const controller = new AbortController();
    const timer = setTimeout(() => {
      setLoading(true);
      searchFn(trimmedQuery, controller.signal)
        .then((nextResults) => {
          if (controller.signal.aborted) return;
          setResults(nextResults);
          setSearchedQuery(trimmedQuery);
          setHighlightedIndex(-1);
          setLoading(false);
        })
        .catch(() => {
          if (controller.signal.aborted) return;
          setResults([]);
          setSearchedQuery(trimmedQuery);
          setHighlightedIndex(-1);
          setLoading(false);
        });
    }, debounceMs);

    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [canSearch, trimmedQuery, debounceMs, searchFn]);

  const visibleResults = canSearch ? results : [];
  const hasCompletedForQuery = canSearch && searchedQuery === trimmedQuery;
  const showEmptyState = hasCompletedForQuery && !loading && visibleResults.length === 0;
  const showPopover = canSearch && (loading || visibleResults.length > 0 || showEmptyState);
  const activeOptionId =
    showPopover && highlightedIndex >= 0 && highlightedIndex < visibleResults.length
      ? `${listboxId}-opt-${highlightedIndex}`
      : undefined;

  const closeDropdown = () => {
    setIsOpen(false);
    setLoading(false);
    setHighlightedIndex(-1);
  };

  const handleBlur = () => {
    closeDropdown();
    setIsEditing(false);
  };

  const selectItem = (item: TickerSearchResult) => {
    rememberTickerDisplayLabel(item.symbol, item.display);
    closeDropdown();
    setIsEditing(false);
    setResults([]);
    setSearchedQuery(null);
    onChange(item.symbol);
  };

  const handleInputChange = (raw: string) => {
    const normalized = transformInput(raw);
    const searchable = shouldSearchTickerQuery(normalized);
    setIsEditing(true);
    setIsOpen(searchable);
    setHighlightedIndex(-1);
    if (!searchable) {
      setLoading(false);
      setResults([]);
      setSearchedQuery(null);
    }
    onChange(normalized);
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown' && visibleResults.length > 0) {
      e.preventDefault();
      setHighlightedIndex((prev) => (prev < visibleResults.length - 1 ? prev + 1 : 0));
      return;
    }

    if (e.key === 'ArrowUp' && visibleResults.length > 0) {
      e.preventDefault();
      setHighlightedIndex((prev) => (prev <= 0 ? visibleResults.length - 1 : prev - 1));
      return;
    }

    if (e.key === 'Escape' && showPopover) {
      e.preventDefault();
      closeDropdown();
      return;
    }

    if (e.key === 'Enter') {
      if (showPopover && highlightedIndex >= 0 && highlightedIndex < visibleResults.length) {
        e.preventDefault();
        selectItem(visibleResults[highlightedIndex]);
        return;
      }
      closeDropdown();
    }

    onKeyDown?.(e);
  };

  return (
    <div className="relative w-full">
      <input
        id={id}
        type="text"
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={showPopover}
        aria-controls={showPopover ? listboxId : undefined}
        aria-activedescendant={activeOptionId}
        aria-label={ariaLabel}
        aria-invalid={ariaInvalid}
        autoComplete="off"
        spellCheck={false}
        required={required}
        disabled={disabled}
        value={displayedValue}
        title={displayedValue !== value && value ? value : undefined}
        placeholder={placeholder}
        onChange={(e) => handleInputChange(e.target.value)}
        onKeyDown={handleKeyDown}
        onBlur={handleBlur}
        className={className}
      />

      {showPopover && (
        <div
          id={listboxId}
          role="listbox"
          className={`absolute top-full z-50 mt-1.5 max-h-72 min-w-full w-80 max-w-[calc(100vw-2rem)] overflow-y-auto rounded-xl border border-slate-700/90 bg-slate-950/95 p-1 shadow-2xl shadow-black/70 backdrop-blur-md ${
            dropdownAlign === 'right' ? 'right-0' : 'left-0'
          }`}
        >
          {loading && visibleResults.length === 0 && (
            <div className="px-3 py-2 text-xs text-slate-400">Searching tickers…</div>
          )}

          {visibleResults.map((item, idx) => {
            const badge = ASSET_KIND_BADGE[item.asset_kind];
            const liquidity = formatLiquidityUsd(item.liquidity_usd);
            const isActive = idx === highlightedIndex;
            return (
              <button
                key={item.symbol}
                id={`${listboxId}-opt-${idx}`}
                type="button"
                role="option"
                aria-selected={isActive}
                onMouseDown={(e) => {
                  e.preventDefault();
                  selectItem(item);
                }}
                onMouseEnter={() => setHighlightedIndex(idx)}
                className={`flex w-full flex-col gap-0.5 rounded-lg px-2.5 py-2 text-left transition-colors ${
                  isActive
                    ? 'bg-slate-800/90 text-slate-50'
                    : 'text-slate-200 hover:bg-slate-800/60'
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-1.5">
                    <span className="truncate font-mono text-xs font-semibold text-slate-100">
                      {item.display}
                    </span>
                    <span
                      className={`shrink-0 rounded border px-1.5 py-0.5 text-[10px] font-medium leading-none ${badge.className}`}
                    >
                      {badge.label}
                    </span>
                  </div>
                  {item.exchange && (
                    <span className="shrink-0 font-mono text-[10px] text-slate-400">
                      {item.exchange}
                    </span>
                  )}
                </div>
                <div className="flex items-center justify-between gap-2 text-[11px] text-slate-400">
                  <span className="truncate">{item.name}</span>
                  {liquidity && (
                    <span className="shrink-0 font-mono text-[10px] text-cyan-300/90">
                      {liquidity}
                    </span>
                  )}
                </div>
              </button>
            );
          })}

          {showEmptyState && (
            <div className="px-3 py-2 text-xs text-slate-400">
              No matches — you can still enter any symbol or{' '}
              <code className="font-mono text-slate-300">chain:0x…</code> address.
            </div>
          )}
        </div>
      )}
    </div>
  );
}
