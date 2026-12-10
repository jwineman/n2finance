import { ArrowRight, ChevronDown, ChevronUp, Filter, MapPin, RefreshCw } from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  classifyEventPin,
  classifyStrategyVisualKind,
  EMPTY_REBALANCE_FILTER,
  extractRebalanceStrategyOptions,
  filterRebalanceEvents,
  type EventPinTone,
  type RebalanceEventFilter,
  type TradeSideFilter,
} from '../lib/rebalanceEvents';
import {
  DEFAULT_LONG_TERM_TAX_PCT,
  DEFAULT_SHORT_TERM_TAX_PCT,
  estimateEventTaxImpact,
  selectLotGain,
} from '../lib/taxEstimate';
import type { PortfolioResult, RebalanceEvent } from '../types';
import { formatCurrency } from '../utils';
import type { TaxSettings } from './TaxEstimateCard';

interface RebalanceHistoryProps {
  portfolio: PortfolioResult;
  filter?: RebalanceEventFilter;
  onChangeFilter?: (next: RebalanceEventFilter) => void;
  selectedEventDates?: readonly string[];
  onToggleEvent?: (event: RebalanceEvent) => void;
  onClearSelectedEvents?: () => void;
  taxSettings?: TaxSettings;
}

const DEFAULT_TAX_SETTINGS: TaxSettings = {
  lotMethod: 'fifo',
  shortTermRatePct: DEFAULT_SHORT_TERM_TAX_PCT,
  longTermRatePct: DEFAULT_LONG_TERM_TAX_PCT,
};

function formatSignedCurrency(val: number): string {
  if (Math.abs(val) < 0.5) return '$0';
  const sign = val > 0 ? '+' : '-';
  return `${sign}${formatCurrency(Math.abs(val), 0)}`;
}

export function RebalanceHistory({
  portfolio,
  filter,
  onChangeFilter,
  selectedEventDates,
  onToggleEvent,
  onClearSelectedEvents,
  taxSettings = DEFAULT_TAX_SETTINGS,
}: RebalanceHistoryProps) {
  const [expanded, setExpanded] = useState(true);
  const [localFilter, setLocalFilter] = useState<RebalanceEventFilter>(EMPTY_REBALANCE_FILTER);
  const [localSelectedEventDates, setLocalSelectedEventDates] = useState<readonly string[]>([]);

  const { lotMethod, shortTermRatePct, longTermRatePct } = taxSettings;

  const activeFilter = filter ?? localFilter;
  const activeSelectedDates = selectedEventDates ?? localSelectedEventDates;
  const selectedDateSet = useMemo(() => new Set(activeSelectedDates), [activeSelectedDates]);

  const updateFilter = (patch: Partial<RebalanceEventFilter>) => {
    const next: RebalanceEventFilter = { ...activeFilter, ...patch };
    if (onChangeFilter) {
      onChangeFilter(next);
    } else {
      setLocalFilter(next);
    }
  };

  const handleToggleEventSelection = (ev: RebalanceEvent) => {
    if (onToggleEvent) {
      onToggleEvent(ev);
    } else {
      setLocalSelectedEventDates((prev) =>
        prev.includes(ev.date) ? prev.filter((d) => d !== ev.date) : [...prev, ev.date]
      );
    }
  };

  const handleClearPinned = () => {
    if (onClearSelectedEvents) {
      onClearSelectedEvents();
    } else {
      setLocalSelectedEventDates([]);
    }
  };

  const events = portfolio.rebalance_events;
  const totalCount = portfolio.rebalance_count || events.length;
  const tickers = portfolio.allocations.map((a) => a.ticker);

  const strategyOptions = useMemo(
    () =>
      extractRebalanceStrategyOptions(events, portfolio.strategies).filter((opt) => {
        const kind = classifyStrategyVisualKind(opt.strategy);
        return kind !== 'vol_targeting' && kind !== 'risk_parity';
      }),
    [events, portfolio.strategies]
  );

  const filteredEvents = useMemo(
    () => filterRebalanceEvents(events, activeFilter, portfolio.strategies),
    [events, activeFilter, portfolio.strategies]
  );

  const hasAnyFilter = Boolean(
    activeFilter.strategy || activeFilter.tradeSide !== 'all' || activeFilter.ticker
  );

  return (
    <section
      aria-label="Rebalance Event Log"
      className="overflow-hidden rounded-2xl border border-slate-800/90 bg-slate-900/75 shadow-xl shadow-black/30"
    >
      <button
        type="button"
        onClick={() => setExpanded((prev) => !prev)}
        aria-expanded={expanded}
        aria-controls="rebalance-event-log-panel"
        className="flex w-full flex-wrap items-center justify-between gap-2 px-5 py-4 text-left transition hover:opacity-90"
      >
        <div className="flex items-center gap-2">
          <RefreshCw className="h-4 w-4 text-emerald-400" />
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
                Rebalance Event Log
              </h3>
              <span className="rounded-md border border-slate-700/80 bg-slate-950/80 px-2 py-0.5 font-mono text-[11px] font-medium text-emerald-300">
                {portfolio.label}
              </span>
            </div>
            <p className="mt-0.5 text-xs text-slate-400">
              {portfolio.strategies && portfolio.strategies.length > 0
                ? `Managed by strategies: ${portfolio.strategies.join(' · ')}`
                : totalCount > 0
                  ? 'Triggered by attached portfolio strategies'
                  : 'Rebalancing disabled (Buy & Hold)'}
            </p>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          {activeFilter.strategy && (
            <span className="inline-flex items-center gap-1 rounded-full border border-sky-500/40 bg-sky-500/15 px-2.5 py-1 font-mono text-[11px] font-medium text-sky-200">
              <Filter className="h-3 w-3 text-sky-400" aria-hidden="true" />
              {activeFilter.strategy}
            </span>
          )}
          {activeSelectedDates.length > 0 && (
            <span className="inline-flex items-center gap-1 rounded-full border border-amber-500/40 bg-amber-500/15 px-2.5 py-1 font-mono text-[11px] font-medium text-amber-200">
              <MapPin className="h-3 w-3 text-amber-400" aria-hidden="true" />
              {activeSelectedDates.length} pinned
            </span>
          )}
          <span className="rounded-full border border-slate-700 bg-slate-950/70 px-3 py-1 font-mono text-xs text-slate-300">
            {totalCount} {totalCount === 1 ? 'event' : 'events'}
          </span>
          <span className="inline-flex items-center gap-1 rounded-lg border border-slate-700/80 bg-slate-800/60 px-2.5 py-1 text-xs font-medium text-slate-300">
            {expanded ? (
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
        </div>
      </button>

      {expanded && (
        <div id="rebalance-event-log-panel" className="border-t border-slate-800/80">
          {events.length === 0 ? (
            <div className="px-5 py-8 text-center text-sm text-slate-500">
              {portfolio.strategies && portfolio.strategies.length > 0
                ? 'No strategy triggered a rebalance during this period.'
                : 'Buy & Hold mode — no rebalance trades were executed.'}
            </div>
          ) : (
            <>
              <div className="space-y-2.5 border-b border-slate-800/80 bg-slate-950/35 px-5 py-3">
                {strategyOptions.length > 0 && (
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="inline-flex items-center gap-1 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                        <Filter className="h-3 w-3 text-slate-500" aria-hidden="true" />
                        Strategy
                      </span>
                      <div
                        role="group"
                        aria-label="Filter rebalance events by strategy"
                        className="flex flex-wrap items-center gap-1.5"
                      >
                        <button
                          type="button"
                          aria-pressed={activeFilter.strategy === null}
                          onClick={() => updateFilter({ strategy: null })}
                          className={`rounded-full border px-2.5 py-0.5 font-mono text-[11px] font-medium transition ${
                            activeFilter.strategy === null
                              ? 'border-emerald-500/50 bg-emerald-500/20 text-emerald-300'
                              : 'border-slate-700/80 bg-slate-950/70 text-slate-400 hover:border-slate-600 hover:text-slate-200'
                          }`}
                        >
                          All ({events.length})
                        </button>
                        {strategyOptions.map((opt) => {
                          const isSelectedStrategy = activeFilter.strategy === opt.strategy;
                          const visualKind = classifyStrategyVisualKind(opt.strategy);
                          const hint =
                            visualKind === 'trend_following'
                              ? 'Pin Trend events on chart color-coded green (Full), yellow (Half), or red (Zero)'
                              : `Filter log and pin all ${opt.strategy} rebalances on the graph`;
                          return (
                            <button
                              key={opt.strategy}
                              type="button"
                              aria-pressed={isSelectedStrategy}
                              onClick={() =>
                                updateFilter({ strategy: isSelectedStrategy ? null : opt.strategy })
                              }
                              title={
                                isSelectedStrategy
                                  ? `Clear ${opt.strategy} chart overlay and filter`
                                  : hint
                              }
                              className={`rounded-full border px-2.5 py-0.5 font-mono text-[11px] font-medium transition ${
                                isSelectedStrategy
                                  ? 'border-sky-500/50 bg-sky-500/20 text-sky-200'
                                  : 'border-slate-700/80 bg-slate-950/70 text-slate-300 hover:border-sky-500/40 hover:text-sky-200'
                              }`}
                            >
                              {opt.strategy} ({opt.count})
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                )}

                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-3">
                    <div className="flex items-center gap-2">
                      <span className="text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                        Trades
                      </span>
                      <div
                        role="group"
                        aria-label="Filter rebalance events by trade side"
                        className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-[11px]"
                      >
                        {(
                          [
                            { value: 'all', label: 'All' },
                            { value: 'buy', label: 'Buys' },
                            { value: 'sell', label: 'Sells' },
                          ] as const
                        ).map((item) => {
                          const isActive = activeFilter.tradeSide === item.value;
                          const activeClass =
                            item.value === 'buy'
                              ? 'bg-emerald-500/20 text-emerald-300'
                              : item.value === 'sell'
                                ? 'bg-rose-500/20 text-rose-300'
                                : 'bg-slate-800 text-slate-100';
                          return (
                            <button
                              key={item.value}
                              type="button"
                              aria-pressed={isActive}
                              onClick={() =>
                                updateFilter({ tradeSide: item.value as TradeSideFilter })
                              }
                              className={`rounded-md px-2.5 py-0.5 font-mono font-semibold transition ${
                                isActive ? activeClass : 'text-slate-400 hover:text-slate-200'
                              }`}
                            >
                              {item.label}
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    {tickers.length > 0 && (
                      <div className="flex items-center gap-1.5">
                        <label
                          htmlFor="rebalance-ticker-filter"
                          className="text-[11px] font-semibold tracking-wider text-slate-400 uppercase"
                        >
                          Ticker
                        </label>
                        <div className="relative">
                          <select
                            id="rebalance-ticker-filter"
                            aria-label="Filter rebalance events by ticker"
                            value={activeFilter.ticker ?? ''}
                            onChange={(e) =>
                              updateFilter({ ticker: e.target.value ? e.target.value : null })
                            }
                            className="appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1 pr-7 pl-2.5 font-mono text-[11px] text-slate-200 focus:border-emerald-500 focus:outline-none"
                          >
                            <option value="">All tickers</option>
                            {tickers.map((t) => (
                              <option key={t} value={t}>
                                {t}
                              </option>
                            ))}
                          </select>
                          <ChevronDown
                            className="pointer-events-none absolute top-1/2 right-2 h-3 w-3 -translate-y-1/2 text-slate-400"
                            aria-hidden="true"
                          />
                        </div>
                      </div>
                    )}
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    {activeSelectedDates.length > 0 && (
                      <button
                        type="button"
                        onClick={handleClearPinned}
                        className="rounded-md border border-amber-500/35 bg-amber-500/10 px-2 py-0.5 font-mono text-[11px] text-amber-200 transition hover:bg-amber-500/20"
                      >
                        Unpin all ({activeSelectedDates.length})
                      </button>
                    )}
                    <span className="text-[11px] text-slate-500">
                      Click multiple rows to compare events on the graph.
                    </span>
                  </div>
                </div>
              </div>

              <div className="max-h-[340px] overflow-auto">
                {totalCount > events.length && (
                  <div className="border-b border-slate-800/80 bg-slate-950/60 px-5 py-2 text-[11px] text-slate-400">
                    Showing latest {events.length} of {totalCount} rebalance events
                  </div>
                )}
                {hasAnyFilter && (
                  <div className="border-b border-slate-800/80 bg-sky-500/5 px-5 py-2 text-[11px] text-sky-200">
                    Showing {filteredEvents.length} of {events.length} matching events
                    {activeFilter.strategy ? ` · ${activeFilter.strategy}` : ''}
                    {activeFilter.tradeSide !== 'all'
                      ? ` · ${activeFilter.tradeSide === 'buy' ? 'Buys' : 'Sells'}`
                      : ''}
                    {activeFilter.ticker ? ` · ${activeFilter.ticker}` : ''}
                  </div>
                )}
                {filteredEvents.length === 0 ? (
                  <div className="px-5 py-6 text-center text-xs text-slate-400">
                    {activeFilter.tradeSide !== 'all' && !activeFilter.ticker
                      ? `No net-cash ${activeFilter.tradeSide === 'buy' ? 'buy' : 'sell'} events in this window — pick a specific ticker above to filter individual ${activeFilter.tradeSide.toUpperCase()} trades.`
                      : 'No rebalance events match the current filter.'}
                  </div>
                ) : (
                  <table className="w-full min-w-[660px] border-collapse text-left">
                    <thead className="sticky top-0 bg-slate-950/95 backdrop-blur">
                      <tr className="border-b border-slate-800/80 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                        <th className="px-5 py-2.5">#</th>
                        <th className="px-4 py-2.5">Date</th>
                        <th className="px-4 py-2.5">Trigger</th>
                        <th className="px-4 py-2.5 text-right">Portfolio Value</th>
                        <th className="px-4 py-2.5 text-right">ST / LT Gain &amp; Est. Tax</th>
                        <th className="px-5 py-2.5">Weights (Before → After) &amp; Netted Trades</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-slate-800/60 text-xs">
                      {filteredEvents.map((ev, idx) => {
                        const driftTriggerTickers = new Set(
                          (ev.triggers ?? [])
                            .filter((t) => t.kind === 'drift_band')
                            .map((t) => t.ticker)
                        );
                        const hasCash =
                          ev.weights_before.CASH !== undefined || ev.weights_after.CASH !== undefined;
                        const rowTickers =
                          hasCash && !tickers.includes('CASH') ? [...tickers, 'CASH'] : tickers;
                        const isPinned = selectedDateSet.has(ev.date);
                        const isAutoPinnedByFilter =
                          activeFilter.tradeSide !== 'all' ||
                          activeFilter.ticker !== null ||
                          (activeFilter.strategy !== null &&
                            classifyStrategyVisualKind(activeFilter.strategy) !== 'vol_targeting' &&
                            classifyStrategyVisualKind(activeFilter.strategy) !== 'risk_parity');
                        const pinInfo = isAutoPinnedByFilter
                          ? classifyEventPin(
                              ev,
                              activeFilter,
                              portfolio.strategy_telemetry ?? [],
                              portfolio.allocations
                            )
                          : null;
                        const pinToneClasses: Record<EventPinTone, { icon: string; badge: string }> = {
                          green: {
                            icon: 'text-emerald-400',
                            badge: 'border-emerald-500/40 bg-emerald-500/15 text-emerald-300',
                          },
                          yellow: {
                            icon: 'text-yellow-400',
                            badge: 'border-yellow-500/40 bg-yellow-500/15 text-yellow-200',
                          },
                          red: {
                            icon: 'text-rose-400',
                            badge: 'border-rose-500/40 bg-rose-500/15 text-rose-300',
                          },
                          sky: {
                            icon: 'text-sky-400',
                            badge: 'border-sky-500/40 bg-sky-500/15 text-sky-200',
                          },
                        };

                      return (
                        <tr
                          key={ev.date}
                          data-selected={isPinned ? 'true' : undefined}
                          onClick={(e) => {
                            if ((e.target as HTMLElement).closest('button')) return;
                            handleToggleEventSelection(ev);
                          }}
                          className={`cursor-pointer transition ${
                            isPinned
                              ? 'bg-amber-500/15 ring-1 ring-inset ring-amber-400/50'
                              : 'hover:bg-slate-800/35'
                          }`}
                        >
                          <td className="tabular-nums px-5 py-2.5 font-mono text-slate-500">
                            {idx + 1}
                          </td>
                          <td className="tabular-nums px-4 py-2.5 font-mono font-medium text-slate-200">
                            <div className="flex items-center gap-1.5">
                              <button
                                type="button"
                                aria-pressed={isPinned}
                                aria-label={`${isPinned ? 'Unpin' : 'Highlight'} rebalance on ${ev.date} on growth graph`}
                                onClick={() => handleToggleEventSelection(ev)}
                                className={`inline-flex items-center gap-1.5 rounded-md px-1.5 py-0.5 font-mono text-xs font-medium transition ${
                                  isPinned
                                    ? 'bg-amber-500/20 text-amber-200'
                                    : 'text-slate-200 hover:bg-slate-800 hover:text-amber-200'
                                }`}
                              >
                                <MapPin
                                  className={`h-3 w-3 shrink-0 ${
                                    isPinned
                                      ? 'text-amber-400'
                                      : pinInfo
                                        ? pinToneClasses[pinInfo.tone].icon
                                        : 'text-slate-600'
                                  }`}
                                  aria-hidden="true"
                                />
                                {ev.date}
                              </button>
                              {pinInfo && pinInfo.tone !== 'sky' && (
                                <span
                                  className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${pinToneClasses[pinInfo.tone].badge}`}
                                >
                                  {pinInfo.outcomeLabel}
                                </span>
                              )}
                            </div>
                          </td>
                        <td className="px-4 py-2.5">
                          <div className="flex flex-wrap items-center gap-1">
                            {ev.triggers.map((trig, trigIdx) => {
                              if (trig.kind === 'signal') {
                                return (
                                  <span
                                    key={`${trig.kind}-${trig.strategy}-${trigIdx}`}
                                    className="inline-flex items-center rounded-md border border-sky-500/40 bg-sky-500/15 px-2 py-0.5 font-mono text-[11px] font-semibold text-sky-200"
                                  >
                                    {trig.strategy}
                                  </span>
                                );
                              }
                              const label =
                                trig.kind === 'drift_band' ? trig.ticker : trig.strategy;
                              return (
                                <span
                                  key={`${trig.kind}-${label}-${trigIdx}`}
                                  className="inline-flex items-center gap-1.5 rounded-md border border-slate-700/80 bg-slate-950 px-2 py-0.5 font-mono"
                                >
                                  <span className="font-semibold text-slate-100">{label}</span>
                                  {Math.abs(trig.drift_pct) >= 0.005 && (
                                    <span
                                      className={
                                        trig.drift_pct > 0
                                          ? 'text-emerald-400'
                                          : 'text-amber-400'
                                      }
                                    >
                                      {trig.drift_pct > 0 ? '+' : ''}
                                      {trig.drift_pct.toFixed(2)}%
                                    </span>
                                  )}
                                </span>
                              );
                            })}
                          </div>
                        </td>
                        <td className="tabular-nums px-4 py-2.5 text-right font-mono text-slate-200">
                          {formatCurrency(ev.portfolio_value, 2)}
                        </td>
                        <td className="tabular-nums px-4 py-2.5 text-right font-mono text-[11px]">
                          {(() => {
                            const g = selectLotGain(ev.realized_gains, lotMethod);
                            const hasSt = Math.abs(g.short_term) >= 0.5;
                            const hasLt = Math.abs(g.long_term) >= 0.5;
                            if (!hasSt && !hasLt) {
                              return <span className="text-slate-600">$0</span>;
                            }
                            const evTax = estimateEventTaxImpact(
                              g,
                              shortTermRatePct,
                              longTermRatePct
                            );
                            return (
                              <div className="space-y-0.5">
                                <div className="flex justify-end gap-1.5 text-[10px]">
                                  {hasSt && (
                                    <span
                                      className={
                                        g.short_term > 0 ? 'text-amber-300' : 'text-emerald-300'
                                      }
                                    >
                                      ST {formatSignedCurrency(g.short_term)}
                                    </span>
                                  )}
                                  {hasLt && (
                                    <span
                                      className={
                                        g.long_term > 0 ? 'text-sky-300' : 'text-emerald-300'
                                      }
                                    >
                                      LT {formatSignedCurrency(g.long_term)}
                                    </span>
                                  )}
                                </div>
                                <div
                                  className={`text-[11px] font-semibold ${
                                    evTax > 0.5
                                      ? 'text-amber-200'
                                      : evTax < -0.5
                                        ? 'text-emerald-300'
                                        : 'text-slate-400'
                                  }`}
                                >
                                  {evTax < -0.5
                                    ? `${formatSignedCurrency(evTax)} tax`
                                    : `${formatCurrency(Math.max(0, evTax), 0)} tax`}
                                </div>
                              </div>
                            );
                          })()}
                        </td>
                        <td className="px-5 py-2.5 font-mono text-[11px] text-slate-300">
                          <div className="flex flex-wrap items-center gap-1.5">
                            {rowTickers.map((t) => {
                              const before = ev.weights_before[t] ?? 0;
                              const after = ev.weights_after[t] ?? 0;
                              const isTrigger = driftTriggerTickers.has(t);
                              return (
                                <span
                                  key={t}
                                  className={`inline-flex items-center gap-1 rounded px-1.5 py-0.5 ${
                                    isTrigger
                                      ? 'bg-amber-500/15 text-amber-200'
                                      : t === 'CASH'
                                        ? 'bg-sky-500/15 text-sky-200'
                                        : 'bg-slate-800/70 text-slate-400'
                                  }`}
                                >
                                  <span>{t}</span>
                                  <span className="tabular-nums">{before.toFixed(1)}%</span>
                                  <ArrowRight className="h-2.5 w-2.5 text-slate-500" />
                                  <span className="tabular-nums text-slate-200">
                                    {Number(after.toFixed(1))}%
                                  </span>
                                </span>
                              );
                            })}
                          </div>
                          {ev.trades && ev.trades.length > 0 && (
                            <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
                              {ev.trades.map((trade) => (
                                <span
                                  key={`${trade.side}-${trade.ticker}`}
                                  className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 text-[10px] font-semibold ${
                                    trade.side === 'buy'
                                      ? 'border-emerald-500/30 bg-emerald-500/10 text-emerald-300'
                                      : 'border-rose-500/30 bg-rose-500/10 text-rose-300'
                                  }`}
                                >
                                  <span>
                                    {trade.side === 'buy' ? 'BUY' : 'SELL'} {trade.ticker}
                                  </span>
                                  <span className="tabular-nums">
                                    {formatCurrency(trade.dollar_amount, 0)}
                                  </span>
                                </span>
                              ))}
                            </div>
                          )}
                        </td>
                      </tr>
                    );
                  })}
                    </tbody>
                  </table>
                )}
              </div>
            </>
          )}
        </div>
      )}
    </section>
  );
}
