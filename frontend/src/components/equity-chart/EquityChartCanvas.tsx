import {
  CartesianGrid,
  Line,
  LineChart,
  ReferenceArea,
  ReferenceDot,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import {
  EVENT_PIN_HEX,
  formatRebalanceTriggersSummary,
  TREND_REGIME_HEX,
} from '../../lib/rebalanceEvents';
import type { RebalanceEvent } from '../../types';
import { formatCurrency, formatPct } from '../../utils';
import { useEquityChart, type EquityPlotRow } from './EquityChartContext';

interface TooltipPayloadEntry {
  dataKey?: string | number;
  name?: string | number;
  value?: number | string;
  color?: string;
  payload?: EquityPlotRow;
}

interface EquityTooltipProps {
  active?: boolean;
  payload?: readonly TooltipPayloadEntry[];
  label?: string | number;
  initialCapital: number;
  rebalanceEventByDate?: ReadonlyMap<string, RebalanceEvent>;
}

function EquityTooltip({
  active,
  payload,
  label,
  initialCapital,
  rebalanceEventByDate,
}: EquityTooltipProps) {
  if (!active || !payload || payload.length === 0) return null;
  const point = payload[0]?.payload;
  const dateKey = String(label ?? '');
  const matchedEvent = rebalanceEventByDate?.get(dateKey);
  const sorted = [...payload]
    .filter((p) => typeof p.value === 'number')
    .sort((a, b) => Number(b.value) - Number(a.value));

  return (
    <div className="min-w-[230px] max-w-[calc(100vw-3rem)] rounded-xl border border-slate-700/90 bg-slate-950/95 p-3 shadow-2xl backdrop-blur">
      <div className="mb-2 flex items-center justify-between gap-2 border-b border-slate-800 pb-1.5">
        <span className="font-mono text-xs font-semibold text-slate-200">{dateKey}</span>
        {matchedEvent ? (
          <span className="max-w-[180px] truncate rounded bg-amber-500/20 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-amber-300">
            {formatRebalanceTriggersSummary(matchedEvent.triggers ?? [])}
          </span>
        ) : point?.rebalanced ? (
          <span className="rounded bg-emerald-500/20 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-300">
            Rebalanced
          </span>
        ) : null}
      </div>
      <div className="space-y-1.5">
        {sorted.map((entry) => {
          const val = Number(entry.value);
          const ret = val / initialCapital - 1;
          return (
            <div
              key={String(entry.dataKey)}
              className="flex items-center justify-between gap-4 text-xs"
            >
              <span className="flex items-center gap-1.5 font-mono text-slate-300">
                <span
                  className="h-2 w-2 rounded-full"
                  style={{ backgroundColor: entry.color }}
                />
                {String(entry.name)}
              </span>
              <span className="tabular-nums font-mono font-medium text-slate-100">
                {formatCurrency(val, 0)}{' '}
                <span className={ret >= 0 ? 'text-emerald-400' : 'text-rose-400'}>
                  ({formatPct(ret, 1, true)})
                </span>
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function EquityChartCanvas() {
  const { state, actions, meta } = useEquityChart();
  const {
    data,
    hidden,
    scale,
    activePortfolioKey,
    showDcaDollars,
    seriesMeta,
    chartData,
    rebalanceEventByDate,
    trendRegimeSummary,
    rebalanceDates,
    classifiedOverlayPins,
    selectedRebalanceDateSet,
    selectedRebalanceEvents,
  } = state;

  return (
    <div ref={meta.chartContainerRef} className="mt-4 h-[350px] w-full">
      <ResponsiveContainer width="100%" height="100%">
        <LineChart
          data={[...chartData]}
          syncId="equity-sync"
          margin={{ top: 10, right: 12, left: 4, bottom: 4 }}
        >
          <CartesianGrid stroke="#1e293b" strokeDasharray="3 3" vertical={false} />
          <XAxis
            dataKey="date"
            stroke="#64748b"
            tick={{ fill: '#94a3b8', fontSize: 11, fontFamily: 'JetBrains Mono' }}
            tickMargin={8}
            minTickGap={48}
            tickFormatter={(v: string) => v.slice(0, 7)}
          />
          <YAxis
            scale={scale === 'log' ? 'log' : 'auto'}
            domain={['auto', 'auto']}
            stroke="#64748b"
            tick={{ fill: '#94a3b8', fontSize: 11, fontFamily: 'JetBrains Mono' }}
            width={68}
            tickFormatter={(v: number) =>
              v >= 1000 ? `$${(v / 1000).toFixed(v >= 100_000 ? 0 : 1)}k` : `$${v.toFixed(0)}`
            }
          />
          <Tooltip
            content={({ active, payload, label }) => (
              <EquityTooltip
                active={active}
                payload={payload as readonly TooltipPayloadEntry[] | undefined}
                label={label}
                initialCapital={data.initial_capital}
                rebalanceEventByDate={rebalanceEventByDate}
              />
            )}
          />

          {trendRegimeSummary.bands.map((band) => (
            <ReferenceArea
              key={`trend-band-${band.startDate}-${band.regime}`}
              x1={band.startDate}
              x2={band.endDate}
              fill={TREND_REGIME_HEX[band.regime]}
              fillOpacity={0.15}
              strokeOpacity={0}
              ifOverflow="hidden"
            />
          ))}

          {rebalanceDates.map((d) => (
            <ReferenceLine
              key={`tick-${d}`}
              x={d}
              stroke="#10b981"
              strokeOpacity={0.28}
              strokeDasharray="2 3"
            />
          ))}

          {classifiedOverlayPins.map((pin) => {
            if (selectedRebalanceDateSet.has(pin.event.date)) return null;
            return (
              <ReferenceLine
                key={`overlay-line-${pin.event.date}`}
                x={pin.event.date}
                stroke={EVENT_PIN_HEX[pin.tone]}
                strokeOpacity={0.78}
                strokeWidth={1.75}
                strokeDasharray="4 3"
              />
            );
          })}

          {selectedRebalanceEvents.map((ev) => (
            <ReferenceLine
              key={`pinned-line-${ev.date}`}
              x={ev.date}
              stroke="#f59e0b"
              strokeOpacity={0.95}
              strokeWidth={2.2}
              strokeDasharray="4 3"
            />
          ))}

          {showDcaDollars && (
            <Line
              type="monotone"
              dataKey="__net_invested"
              name="Net Invested"
              stroke="#64748b"
              strokeWidth={1.4}
              strokeDasharray="4 4"
              dot={false}
              connectNulls
              isAnimationActive={false}
            />
          )}

          {seriesMeta.map((s) =>
            hidden[s.key] ? null : (
              <Line
                key={s.key}
                type="monotone"
                dataKey={s.key}
                name={s.label}
                stroke={s.color}
                strokeWidth={s.key === activePortfolioKey || s.isCustomBacktest ? 2.5 : 1.6}
                strokeOpacity={s.key === activePortfolioKey || s.isCustomBacktest ? 1 : 0.85}
                dot={false}
                activeDot={{ r: 4, strokeWidth: 0 }}
                connectNulls
                isAnimationActive={false}
              />
            )
          )}

          {classifiedOverlayPins.length <= 150 &&
            classifiedOverlayPins.map((pin) => {
              if (selectedRebalanceDateSet.has(pin.event.date)) return null;
              const yVal = actions.getActiveYValue(pin.event.date);
              if (yVal === null) return null;
              return (
                <ReferenceDot
                  key={`overlay-dot-${pin.event.date}`}
                  x={pin.event.date}
                  y={yVal}
                  r={4.5}
                  fill={EVENT_PIN_HEX[pin.tone]}
                  stroke="#060a12"
                  strokeWidth={1.75}
                  isFront
                />
              );
            })}

          {selectedRebalanceEvents.map((ev) => {
            const yVal = actions.getActiveYValue(ev.date);
            if (yVal === null) return null;
            return (
              <ReferenceDot
                key={`pinned-dot-${ev.date}`}
                x={ev.date}
                y={yVal}
                r={5.5}
                fill="#f59e0b"
                stroke="#060a12"
                strokeWidth={2}
                isFront
              />
            );
          })}
        </LineChart>
      </ResponsiveContainer>
    </div>
  );
}
