import type {
  AllocationInput,
  RebalanceEvent,
  RebalanceTrigger,
  StrategyKind,
  StrategyMeta,
  StrategyTelemetryPoint,
} from '../types';

export type TradeSideFilter = 'all' | 'buy' | 'sell';

export type StrategyVisualKind =
  | 'vol_targeting'
  | 'risk_parity'
  | 'trend_following'
  | 'discrete';

export type TrendRegime = 'full' | 'half' | 'cash';

export type EventPinTone = 'green' | 'yellow' | 'red' | 'sky';

export interface EventPinClassification {
  readonly tone: EventPinTone;
  readonly outcomeLabel: string;
}

export const EVENT_PIN_HEX: Readonly<Record<EventPinTone, string>> = {
  green: '#10b981',
  yellow: '#eab308',
  red: '#f43f5e',
  sky: '#38bdf8',
};

export const TREND_REGIME_HEX: Readonly<Record<TrendRegime, string>> = {
  full: '#10b981',
  half: '#eab308',
  cash: '#f43f5e',
};

export interface TrendRegimeBand {
  readonly startDate: string;
  readonly endDate: string;
  readonly regime: TrendRegime;
  readonly days: number;
}

export interface TrendRegimeSummary {
  readonly bands: readonly TrendRegimeBand[];
  readonly fullPct: number;
  readonly halfPct: number;
  readonly cashPct: number;
}

export interface RebalanceEventFilter {
  readonly strategy: string | null;
  readonly tradeSide: TradeSideFilter;
  readonly ticker: string | null;
}

export const EMPTY_REBALANCE_FILTER: RebalanceEventFilter = {
  strategy: null,
  tradeSide: 'all',
  ticker: null,
};

export interface RebalanceStrategyFilterOption {
  readonly strategy: string;
  readonly count: number;
  readonly visualKind?: StrategyVisualKind;
}

export interface RebalanceChartMarkers {
  /** Filtered rebalance events matching the active strategy/trade/ticker filters. */
  readonly events: readonly RebalanceEvent[];
  /** Active strategy filter label, if any. */
  readonly strategyLabel: string | null;
  /** How the active strategy filter should be visualized on the chart. */
  readonly strategyVisualKind: StrategyVisualKind;
  /** Active Buy/Sell filter ('all' | 'buy' | 'sell'). */
  readonly tradeSide: TradeSideFilter;
  /** Active ticker filter (e.g. 'IBIT'), or null for all tickers. */
  readonly ticker: string | null;
  /** Multiple individually clicked/pinned rebalance events highlighted prominently on the graph. */
  readonly selectedEvents: readonly RebalanceEvent[];
  /** Full-window strategy telemetry for Trend shading, Vol Targeting exposure, and Risk Parity weights. */
  readonly telemetry: readonly StrategyTelemetryPoint[];
}

const DEFAULT_DRIFT_BAND_LABEL = 'Drift Band';

/** Maps a structured backend `StrategyKind` discriminant to its chart visualization mode. */
export function strategyVisualKindFromTag(kind: StrategyKind): StrategyVisualKind {
  if (kind === 'volatility_targeting') return 'vol_targeting';
  if (kind === 'risk_parity') return 'risk_parity';
  if (kind === 'trend_following') return 'trend_following';
  return 'discrete';
}

/**
 * Classifies a strategy filter name into its dedicated chart visualization mode.
 * Prefers structured `strategyMetadata` emitted by Rust `core/` and falls back to
 * legacy display-name heuristics only for older cached snapshots lacking metadata.
 */
export function classifyStrategyVisualKind(
  strategyName: string | null,
  strategyMetadata?: readonly StrategyMeta[]
): StrategyVisualKind {
  if (!strategyName) return 'discrete';
  const matchedMeta = strategyMetadata?.find((m) => m.name === strategyName);
  if (matchedMeta) {
    return strategyVisualKindFromTag(matchedMeta.kind);
  }
  const trimmed = strategyName.trim();
  if (/^vol(?:atility)?\s*target/i.test(trimmed)) return 'vol_targeting';
  if (/^risk\s*parity/i.test(trimmed)) return 'risk_parity';
  if (/^(?:dual\s*)?trend\b/i.test(trimmed)) return 'trend_following';
  return 'discrete';
}

/**
 * Resolves the display strategy label for drift-band triggers.
 * Prefers structured `strategyMetadata` (`kind === 'drift_band_rebalance'`) when available,
 * falling back to `portfolioStrategies` name matching or `"Drift Band"`.
 */
export function resolveDriftBandStrategyLabel(
  portfolioStrategies?: readonly string[],
  strategyMetadata?: readonly StrategyMeta[]
): string {
  if (strategyMetadata && strategyMetadata.length > 0) {
    const driftMeta = strategyMetadata.filter((m) => m.kind === 'drift_band_rebalance');
    return driftMeta.length === 1 ? driftMeta[0].name : DEFAULT_DRIFT_BAND_LABEL;
  }
  const driftNames = (portfolioStrategies ?? []).filter((name) => /^drift\b/i.test(name.trim()));
  return driftNames.length === 1 ? driftNames[0] : DEFAULT_DRIFT_BAND_LABEL;
}

/** Maps a single RebalanceTrigger to its canonical strategy filter label. */
export function triggerStrategyLabel(
  trigger: RebalanceTrigger,
  portfolioStrategies?: readonly string[],
  strategyMetadata?: readonly StrategyMeta[]
): string {
  if (trigger.kind === 'drift_band') {
    return resolveDriftBandStrategyLabel(portfolioStrategies, strategyMetadata);
  }
  return trigger.strategy;
}

/**
 * Extracts distinct strategy filter options with per-strategy event counts.
 * Multiple triggers from the same strategy on the same date count once.
 * Ordered by `portfolioStrategies` first, followed by first-appearance order.
 */
export function extractRebalanceStrategyOptions(
  events: readonly RebalanceEvent[],
  portfolioStrategies?: readonly string[],
  strategyMetadata?: readonly StrategyMeta[]
): RebalanceStrategyFilterOption[] {
  const counts = new Map<string, number>();

  for (const ev of events) {
    const seenOnDay = new Set<string>();
    for (const trig of ev.triggers ?? []) {
      const label = triggerStrategyLabel(trig, portfolioStrategies, strategyMetadata);
      if (!seenOnDay.has(label)) {
        seenOnDay.add(label);
        counts.set(label, (counts.get(label) ?? 0) + 1);
      }
    }
  }

  const ordered: RebalanceStrategyFilterOption[] = [];
  const emitted = new Set<string>();

  const buildOption = (strategy: string, count: number): RebalanceStrategyFilterOption => ({
    strategy,
    count,
    ...(strategyMetadata && strategyMetadata.length > 0
      ? { visualKind: classifyStrategyVisualKind(strategy, strategyMetadata) }
      : {}),
  });

  for (const strategy of portfolioStrategies ?? []) {
    const count = counts.get(strategy);
    if (count !== undefined && !emitted.has(strategy)) {
      emitted.add(strategy);
      ordered.push(buildOption(strategy, count));
    }
  }

  for (const [strategy, count] of counts.entries()) {
    if (!emitted.has(strategy)) {
      emitted.add(strategy);
      ordered.push(buildOption(strategy, count));
    }
  }

  return ordered;
}

/** Returns events matching `strategyFilter` (or all events when `strategyFilter` is null). */
export function filterRebalanceEventsByStrategy(
  events: readonly RebalanceEvent[],
  strategyFilter: string | null,
  portfolioStrategies?: readonly string[]
): readonly RebalanceEvent[] {
  if (!strategyFilter) return events;
  return events.filter((ev) =>
    (ev.triggers ?? []).some(
      (trig) => triggerStrategyLabel(trig, portfolioStrategies) === strategyFilter
    )
  );
}

/**
 * Computes net dollar flow across an event's trades (`sum(buys) - sum(sells)`).
 * Positive means net deployment from cash (risk-on buy); negative means net sale to cash (risk-off sell).
 */
export function netTradeDollarFlow(ev: RebalanceEvent): number {
  let net = 0;
  for (const trade of ev.trades ?? []) {
    net += trade.side === 'buy' ? trade.dollar_amount : -trade.dollar_amount;
  }
  return net;
}

/**
 * Filters rebalance events by strategy, optional ticker, and trade side (`all` | `buy` | `sell`).
 * - With a specific `ticker`: matches events containing a trade of that ticker (and matching side).
 * - With `ticker === null`: `buy` matches net risk-on buys (`net > $1`); `sell` matches net risk-off sells (`net < -$1`).
 */
export function filterRebalanceEvents(
  events: readonly RebalanceEvent[],
  filter: RebalanceEventFilter,
  portfolioStrategies?: readonly string[]
): readonly RebalanceEvent[] {
  const byStrategy = filterRebalanceEventsByStrategy(events, filter.strategy, portfolioStrategies);
  if (filter.tradeSide === 'all' && !filter.ticker) {
    return byStrategy;
  }

  return byStrategy.filter((ev) => {
    const trades = ev.trades ?? [];
    if (filter.ticker) {
      return trades.some(
        (t) =>
          t.ticker === filter.ticker &&
          (filter.tradeSide === 'all' || t.side === filter.tradeSide)
      );
    }
    const net = netTradeDollarFlow(ev);
    if (filter.tradeSide === 'buy') return net > 1;
    if (filter.tradeSide === 'sell') return net < -1;
    return true;
  });
}

/** Maps a trend exposure scale (`0.0..=1.0`) to a green/yellow/red allocation regime. */
export function classifyTrendRegime(exposure: number): TrendRegime {
  if (exposure >= 0.85) return 'full';
  if (exposure <= 0.15) return 'cash';
  return 'half';
}

/**
 * Builds contiguous green/yellow/red trend allocation bands spanning `visibleDates` from
 * chronologically ordered `telemetry` snapshots (portfolio-wide or per-ticker when `ticker` is set).
 *
 * Each band's `endDate` connects seamlessly to the next band's `startDate` so Recharts
 * `<ReferenceArea>` renders gap-free background shading at any zoom level.
 */
export function buildTrendRegimeBands(
  telemetry: readonly StrategyTelemetryPoint[],
  visibleDates: readonly string[],
  ticker: string | null = null
): TrendRegimeSummary {
  if (telemetry.length === 0 || visibleDates.length === 0) {
    return { bands: [], fullPct: 0, halfPct: 0, cashPct: 0 };
  }

  const rawBands: { startDate: string; endDate: string; regime: TrendRegime; days: number }[] = [];
  let tIdx = 0;
  let fullDays = 0;
  let halfDays = 0;
  let cashDays = 0;

  for (const date of visibleDates) {
    while (tIdx + 1 < telemetry.length && telemetry[tIdx + 1].date <= date) {
      tIdx += 1;
    }
    const pt = telemetry[tIdx];
    if (pt.date > date) continue;

    const exposure =
      ticker && pt.ticker_trend_exposure && pt.ticker_trend_exposure[ticker] !== undefined
        ? pt.ticker_trend_exposure[ticker]
        : pt.trend_exposure;
    const regime = classifyTrendRegime(exposure);

    if (regime === 'full') fullDays += 1;
    else if (regime === 'half') halfDays += 1;
    else cashDays += 1;

    const prev = rawBands[rawBands.length - 1];
    if (prev && prev.regime === regime) {
      prev.endDate = date;
      prev.days += 1;
    } else {
      if (prev) {
        // Connect adjacent bands cleanly at the transition date so there is no unshaded gap.
        prev.endDate = date;
      }
      rawBands.push({ startDate: date, endDate: date, regime, days: 1 });
    }
  }

  const totalDays = fullDays + halfDays + cashDays;
  if (totalDays === 0) {
    return { bands: [], fullPct: 0, halfPct: 0, cashPct: 0 };
  }

  return {
    bands: rawBands,
    fullPct: Math.round((fullDays / totalDays) * 100),
    halfPct: Math.round((halfDays / totalDays) * 100),
    cashPct: Math.round((cashDays / totalDays) * 100),
  };
}

/** Looks up the telemetry snapshot effective on `date` (exact match or latest snapshot `<= date`). */
function findTelemetryForDate(
  telemetry: readonly StrategyTelemetryPoint[],
  date: string
): StrategyTelemetryPoint | undefined {
  let match: StrategyTelemetryPoint | undefined;
  for (const pt of telemetry) {
    if (pt.date <= date) {
      match = pt;
    } else {
      break;
    }
  }
  return match;
}

/**
 * Classifies how a pinned/filtered rebalance event should be color-coded on the chart and log:
 * - Buy / Sell filters -> green (`Buy`) / red (`Sell`)
 * - Trend filter -> green (`Full`), yellow (`Half`), or red (`Zero`) based on ending trend allocation
 * - Ticker-only filter -> green (`Buy`) / red (`Sell`) based on that ticker's trade side
 * - Other discrete strategies (Drift Band / Calendar) -> sky (`Rebalance`)
 */
export function classifyEventPin(
  ev: RebalanceEvent,
  filter: RebalanceEventFilter,
  telemetry: readonly StrategyTelemetryPoint[] = [],
  allocations?: readonly AllocationInput[],
  strategyMetadata?: readonly StrategyMeta[]
): EventPinClassification {
  if (filter.tradeSide === 'buy') {
    return { tone: 'green', outcomeLabel: 'Buy' };
  }
  if (filter.tradeSide === 'sell') {
    return { tone: 'red', outcomeLabel: 'Sell' };
  }

  if (classifyStrategyVisualKind(filter.strategy, strategyMetadata) === 'trend_following') {
    const pt = findTelemetryForDate(telemetry, ev.date);
    let exposure: number;
    if (pt) {
      const tickerExposure =
        filter.ticker !== null ? pt.ticker_trend_exposure?.[filter.ticker] : undefined;
      exposure = tickerExposure !== undefined ? tickerExposure : pt.trend_exposure;
    } else if (filter.ticker) {
      const afterWeight = ev.weights_after[filter.ticker] ?? 0;
      const targetWeight =
        allocations?.find((a) => a.ticker === filter.ticker)?.weight ?? 100;
      exposure =
        afterWeight <= 0.5
          ? 0
          : targetWeight > 0 && afterWeight < targetWeight * 0.75
            ? 0.5
            : 1;
    } else {
      const cashPct = Math.max(0, ev.weights_after.CASH ?? 0);
      exposure = Math.max(0, Math.min(1, 1 - cashPct / 100));
    }

    const regime = classifyTrendRegime(exposure);
    if (regime === 'full') return { tone: 'green', outcomeLabel: 'Full' };
    if (regime === 'half') return { tone: 'yellow', outcomeLabel: 'Half' };
    return { tone: 'red', outcomeLabel: 'Zero' };
  }

  if (filter.ticker) {
    const matched = (ev.trades ?? []).find((t) => t.ticker === filter.ticker);
    if (matched?.side === 'buy') return { tone: 'green', outcomeLabel: 'Buy' };
    if (matched?.side === 'sell') return { tone: 'red', outcomeLabel: 'Sell' };
  }

  return { tone: 'sky', outcomeLabel: 'Rebalance' };
}

/** Formats a single event's triggers into a compact one-line label for chart callouts and tooltips. */
export function formatRebalanceTriggersSummary(
  triggers: readonly RebalanceTrigger[],
  portfolioStrategies?: readonly string[]
): string {
  const parts: string[] = [];
  const seen = new Set<string>();

  for (const trig of triggers) {
    let text: string;
    if (trig.kind === 'drift_band') {
      const sign = trig.drift_pct > 0 ? '+' : '';
      text =
        Math.abs(trig.drift_pct) >= 0.005
          ? `${trig.ticker} ${sign}${trig.drift_pct.toFixed(2)}%`
          : triggerStrategyLabel(trig, portfolioStrategies);
    } else {
      text = trig.strategy;
    }
    if (!seen.has(text)) {
      seen.add(text);
      parts.push(text);
    }
  }

  return parts.join(' · ') || 'Rebalance';
}
