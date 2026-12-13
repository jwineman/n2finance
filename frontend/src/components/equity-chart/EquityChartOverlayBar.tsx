import { Filter, MapPin, X } from 'lucide-react';
import {
  classifyStrategyVisualKind,
  formatRebalanceTriggersSummary,
} from '../../lib/rebalanceEvents';
import { formatCurrency } from '../../utils';
import { useEquityChart } from './EquityChartContext';

export function EquityChartOverlayBar() {
  const { state, actions } = useEquityChart();
  const {
    showDcaDollars,
    dcaSummary,
    strategyFilter,
    hasAnyActiveOverlay,
    rebalanceMarkers,
    strategyVisualKind,
    showTrendShading,
    eventOverlayEvents,
    trendRegimeSummary,
    tickerFilter,
    trendTickers,
    isTrendStrategy,
    tradeSide,
    classifiedOverlayPins,
    trendPinCounts,
    hasActiveTradeFilter,
    selectedRebalanceEvents,
  } = state;

  return (
    <>
      {showDcaDollars && dcaSummary && (
        <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1 rounded-xl border border-emerald-500/25 bg-emerald-500/5 px-3 py-2 font-mono text-[11px] text-slate-300">
          {dcaSummary.total_contributed > 0 && (
            <span>
              Contributed:{' '}
              <strong className="text-emerald-300">
                +{formatCurrency(dcaSummary.total_contributed, 0)}
              </strong>
            </span>
          )}
          {dcaSummary.total_withdrawn > 0 && (
            <span>
              Withdrawn:{' '}
              <strong className="text-amber-300">
                -{formatCurrency(dcaSummary.total_withdrawn, 0)}
              </strong>
            </span>
          )}
          <span>
            Net Invested:{' '}
            <strong className="text-slate-100">{formatCurrency(dcaSummary.net_invested, 0)}</strong>
          </span>
          <span>
            Ending Value:{' '}
            <strong className="text-emerald-200">
              {formatCurrency(dcaSummary.ending_value, 0)}
            </strong>
          </span>
          <span>
            Dollar Gain:{' '}
            <strong
              className={dcaSummary.dollar_gain >= 0 ? 'text-emerald-400' : 'text-rose-400'}
            >
              {dcaSummary.dollar_gain >= 0 ? '+' : ''}
              {formatCurrency(dcaSummary.dollar_gain, 0)}
            </strong>
          </span>
        </div>
      )}

      {(strategyFilter !== undefined || hasAnyActiveOverlay) && (
        <div
          role="region"
          aria-label="Active chart rebalance markers"
          className="mt-3 flex min-h-[42px] flex-wrap items-center justify-between gap-x-4 gap-y-2 rounded-xl border border-slate-800/80 bg-slate-950/50 px-3 py-2 text-xs"
        >
          <div className="flex flex-wrap items-center gap-2">
            {strategyFilter !== undefined ? (
              <>
                <span className="inline-flex items-center gap-1 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                  <Filter className="h-3 w-3 text-slate-500" aria-hidden="true" />
                  Strategy
                </span>
                {strategyFilter.options.length > 0 ? (
                  <div
                    role="group"
                    aria-label="Filter rebalance events by strategy"
                    className="flex flex-wrap items-center gap-1.5"
                  >
                    <button
                      type="button"
                      aria-pressed={strategyFilter.selected === null}
                      onClick={() => strategyFilter.onSelect(null)}
                      className={`rounded-full border px-2.5 py-0.5 font-mono text-[11px] font-medium transition ${
                        strategyFilter.selected === null
                          ? 'border-emerald-500/50 bg-emerald-500/20 text-emerald-300'
                          : 'border-slate-700/80 bg-slate-950/70 text-slate-400 hover:border-slate-600 hover:text-slate-200'
                      }`}
                    >
                      All ({strategyFilter.totalEvents})
                    </button>
                    {strategyFilter.options.map((opt) => {
                      const isSelectedStrategy = strategyFilter.selected === opt.strategy;
                      const visualKind =
                        opt.visualKind ?? classifyStrategyVisualKind(opt.strategy);
                      const hint =
                        visualKind === 'trend_following'
                          ? 'Shade Trend allocation green (Full), yellow (Half), or red (Zero) on the graph and filter the rebalance log'
                          : `Pin all ${opt.strategy} rebalances on the graph and filter the rebalance log`;
                      const countSuffix =
                        isSelectedStrategy && visualKind !== 'trend_following'
                          ? `${opt.count} ${opt.count === 1 ? 'event' : 'events'}`
                          : String(opt.count);
                      return (
                        <span
                          key={opt.strategy}
                          className={`inline-flex items-center rounded-full border font-mono text-[11px] font-medium transition ${
                            isSelectedStrategy
                              ? 'border-sky-500/50 bg-sky-500/20 text-sky-200'
                              : 'border-slate-700/80 bg-slate-950/70 text-slate-300 hover:border-sky-500/40 hover:text-sky-200'
                          }`}
                        >
                          <button
                            type="button"
                            aria-pressed={isSelectedStrategy}
                            onClick={() =>
                              strategyFilter.onSelect(isSelectedStrategy ? null : opt.strategy)
                            }
                            title={
                              isSelectedStrategy
                                ? `Clear ${opt.strategy} chart overlay and filter`
                                : hint
                            }
                            className={`py-0.5 pl-2.5 ${isSelectedStrategy ? 'pr-1.5' : 'pr-2.5'}`}
                          >
                            {opt.strategy} ({countSuffix})
                          </button>
                          {isSelectedStrategy && (
                            <button
                              type="button"
                              onClick={() => {
                                if (actions.onClearStrategyFilter) actions.onClearStrategyFilter();
                                else strategyFilter.onSelect(null);
                              }}
                              aria-label="Clear strategy overlay"
                              title="Clear strategy filter overlay from chart"
                              className="mr-1 flex h-4 w-4 items-center justify-center rounded-full text-sky-300 transition hover:bg-sky-500/30 hover:text-white"
                            >
                              <X className="h-2.5 w-2.5" />
                            </button>
                          )}
                        </span>
                      );
                    })}
                  </div>
                ) : (
                  <span className="font-mono text-[11px] text-slate-600">—</span>
                )}
              </>
            ) : (
              rebalanceMarkers?.strategyLabel && (
                <span className="inline-flex items-center gap-1.5 rounded-full border border-sky-500/40 bg-sky-500/15 py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium text-sky-200">
                  <Filter className="h-3 w-3 text-sky-400" aria-hidden="true" />
                  <span>
                    {rebalanceMarkers.strategyLabel}
                    {strategyVisualKind === 'vol_targeting'
                      ? ' · Gross Exposure chart'
                      : strategyVisualKind === 'risk_parity'
                        ? ' · Portfolio Weights chart'
                        : showTrendShading
                          ? ' · Allocation shading'
                          : ` (${eventOverlayEvents.length} ${eventOverlayEvents.length === 1 ? 'event' : 'events'})`}
                  </span>
                  {actions.onClearStrategyFilter && (
                    <button
                      type="button"
                      onClick={actions.onClearStrategyFilter}
                      aria-label="Clear strategy overlay"
                      title="Clear strategy filter overlay from chart"
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full text-sky-300 transition hover:bg-sky-500/30 hover:text-white"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              )
            )}
          </div>

          {showTrendShading && trendRegimeSummary.bands.length > 0 ? (
            <span className="inline-flex flex-wrap items-center gap-2 rounded-full border border-slate-700/80 bg-slate-900/90 px-2.5 py-0.5 font-mono text-[10px] text-slate-300">
              <span className="text-slate-400">
                Trend shading ({tickerFilter ?? 'Portfolio'}):
              </span>
              {trendTickers.length > 1 && actions.onChangeTickerFilter && (
                <span
                  role="group"
                  aria-label="Trend shading asset selector"
                  className="inline-flex items-center gap-0.5 rounded-md border border-slate-700/70 bg-slate-950/90 p-0.5"
                >
                  <button
                    type="button"
                    aria-pressed={tickerFilter === null}
                    onClick={() => actions.onChangeTickerFilter?.(null)}
                    className={`rounded px-1.5 py-0.5 text-[10px] font-medium transition ${
                      tickerFilter === null
                        ? 'bg-sky-500/25 text-sky-200'
                        : 'text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    Portfolio
                  </button>
                  {trendTickers.map((t) => (
                    <button
                      key={t}
                      type="button"
                      aria-pressed={tickerFilter === t}
                      onClick={() => actions.onChangeTickerFilter?.(t)}
                      className={`rounded px-1.5 py-0.5 text-[10px] font-medium transition ${
                        tickerFilter === t
                          ? 'bg-sky-500/25 text-sky-200'
                          : 'text-slate-400 hover:text-slate-200'
                      }`}
                    >
                      {t}
                    </button>
                  ))}
                </span>
              )}
              <span className="inline-flex items-center gap-1 text-emerald-300">
                <span className="h-2 w-2 rounded-sm bg-emerald-500/70" />
                Full ({trendRegimeSummary.fullPct}%)
              </span>
              <span className="inline-flex items-center gap-1 text-yellow-300">
                <span className="h-2 w-2 rounded-sm bg-yellow-500/70" />
                Half ({trendRegimeSummary.halfPct}%)
              </span>
              <span className="inline-flex items-center gap-1 text-rose-300">
                <span className="h-2 w-2 rounded-sm bg-rose-500/70" />
                Zero ({trendRegimeSummary.cashPct}%)
              </span>
            </span>
          ) : isTrendStrategy && tradeSide === 'all' && classifiedOverlayPins.length > 0 ? (
            <span className="inline-flex items-center gap-2 rounded-full border border-slate-700/80 bg-slate-900/90 px-2.5 py-0.5 font-mono text-[10px] text-slate-300">
              <span className="text-slate-400">
                Trend pins ({tickerFilter ?? 'Portfolio'}):
              </span>
              <span className="inline-flex items-center gap-1 text-emerald-300">
                <span className="h-2 w-2 rounded-full bg-emerald-500" />
                Full ({trendPinCounts.full})
              </span>
              <span className="inline-flex items-center gap-1 text-yellow-300">
                <span className="h-2 w-2 rounded-full bg-yellow-500" />
                Half ({trendPinCounts.half})
              </span>
              <span className="inline-flex items-center gap-1 text-rose-300">
                <span className="h-2 w-2 rounded-full bg-rose-500" />
                Zero ({trendPinCounts.zero})
              </span>
            </span>
          ) : (
            strategyFilter !== undefined && (
              <span
                title="Select a Trend Following strategy to enable Trend shading"
                className="inline-flex flex-wrap items-center gap-2 rounded-full border border-slate-800/80 bg-slate-900/40 px-2.5 py-0.5 font-mono text-[10px] text-slate-500 opacity-50 select-none"
              >
                <span>Trend shading:</span>
                <span
                  role="group"
                  aria-label="Trend shading asset selector"
                  className="inline-flex items-center gap-0.5 rounded-md border border-slate-800/80 bg-slate-950/60 p-0.5"
                >
                  <button
                    type="button"
                    disabled
                    className="cursor-not-allowed rounded px-1.5 py-0.5 text-[10px] font-medium text-slate-500"
                  >
                    Portfolio
                  </button>
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Full
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Half
                </span>
                <span className="inline-flex items-center gap-1">
                  <span className="h-2 w-2 rounded-sm bg-slate-600" />
                  Zero
                </span>
              </span>
            )
          )}

          {(hasActiveTradeFilter || selectedRebalanceEvents.length > 0) && (
            <div className="flex w-full flex-wrap items-center gap-2 border-t border-slate-800/70 pt-2">
              {hasActiveTradeFilter && (
                <span
                  className={`inline-flex items-center gap-1.5 rounded-full border py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium ${
                    tradeSide === 'buy'
                      ? 'border-emerald-500/40 bg-emerald-500/15 text-emerald-200'
                      : tradeSide === 'sell'
                        ? 'border-rose-500/40 bg-rose-500/15 text-rose-200'
                        : 'border-sky-500/40 bg-sky-500/15 text-sky-200'
                  }`}
                >
                  <span>
                    {tradeSide === 'buy' ? 'Buys' : tradeSide === 'sell' ? 'Sells' : 'Trades'}
                    {tickerFilter ? ` · ${tickerFilter}` : ' · Net cash'} (
                    {eventOverlayEvents.length})
                  </span>
                  {actions.onClearTradeFilter && (
                    <button
                      type="button"
                      onClick={actions.onClearTradeFilter}
                      aria-label="Clear trade filter"
                      title="Clear Buy/Sell and ticker filter"
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full opacity-80 transition hover:bg-white/15 hover:opacity-100"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              )}

              {selectedRebalanceEvents.map((ev) => (
                <span
                  key={ev.date}
                  className="inline-flex flex-wrap items-center gap-1.5 rounded-full border border-amber-500/45 bg-amber-500/15 py-0.5 pr-1.5 pl-2.5 font-mono text-[11px] font-medium text-amber-200"
                >
                  <MapPin className="h-3 w-3 text-amber-400" aria-hidden="true" />
                  <span className="font-semibold text-amber-100">{ev.date}</span>
                  <span className="text-amber-300/70">·</span>
                  <span>{formatRebalanceTriggersSummary(ev.triggers ?? [])}</span>
                  <span className="text-amber-300/70">·</span>
                  <span className="tabular-nums text-amber-100">
                    {formatCurrency(ev.portfolio_value, 0)}
                  </span>
                  {actions.onRemoveSelectedEvent && (
                    <button
                      type="button"
                      onClick={() => actions.onRemoveSelectedEvent?.(ev.date)}
                      aria-label={`Clear pinned rebalance ${ev.date}`}
                      title={`Unpin rebalance on ${ev.date} from chart`}
                      className="ml-0.5 flex h-4 w-4 items-center justify-center rounded-full text-amber-300 transition hover:bg-amber-500/30 hover:text-white"
                    >
                      <X className="h-2.5 w-2.5" />
                    </button>
                  )}
                </span>
              ))}

              {selectedRebalanceEvents.length >= 2 && actions.onClearSelectedEvents && (
                <button
                  type="button"
                  onClick={actions.onClearSelectedEvents}
                  aria-label="Clear all pinned rebalances"
                  className="rounded-full border border-slate-700/80 bg-slate-900 px-2.5 py-0.5 font-mono text-[11px] text-slate-300 transition hover:border-amber-500/40 hover:text-amber-200"
                >
                  Clear all ({selectedRebalanceEvents.length})
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </>
  );
}
