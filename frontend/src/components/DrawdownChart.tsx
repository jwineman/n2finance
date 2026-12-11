import { ChevronDown, ChevronUp } from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  CartesianGrid,
  Line,
  LineChart,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import type { CommonBacktestView } from '../types';
import { benchmarkSeriesColor, formatPct } from '../utils';

interface DrawdownChartProps {
  data: CommonBacktestView;
  hidden: Record<string, boolean>;
  className?: string;
  embedded?: boolean;
}

interface DrawdownTooltipEntry {
  dataKey?: string | number;
  name?: string | number;
  value?: number | string;
  color?: string;
}

interface DrawdownTooltipProps {
  active?: boolean;
  payload?: readonly DrawdownTooltipEntry[];
  label?: string | number;
}

function DrawdownTooltip({ active, payload, label }: DrawdownTooltipProps) {
  if (!active || !payload || payload.length === 0) return null;
  const sorted = [...payload]
    .filter((p) => typeof p.value === 'number')
    .sort((a, b) => Number(b.value) - Number(a.value));

  return (
    <div className="min-w-[200px] rounded-xl border border-slate-700/90 bg-slate-950/95 p-3 shadow-2xl backdrop-blur">
      <div className="mb-2 border-b border-slate-800 pb-1.5 font-mono text-xs font-semibold text-slate-200">
        {String(label)}
      </div>
      <div className="space-y-1">
        {sorted.map((entry) => (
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
            <span className="tabular-nums font-mono font-medium text-rose-300">
              {formatPct(Number(entry.value) / 100, 2)}
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

export function DrawdownChart({
  data,
  hidden,
  className = '',
  embedded = false,
}: DrawdownChartProps) {
  const [expanded, setExpanded] = useState(false);

  const chartData = useMemo(() => {
    const raw = data.series;
    const stride = raw.length > 1400 ? Math.ceil(raw.length / 1000) : 1;
    const out: Array<Record<string, string | number>> = [];
    for (let i = 0; i < raw.length; i++) {
      const p = raw[i];
      if (stride === 1 || i === 0 || i === raw.length - 1 || i % stride === 0) {
        const row: Record<string, string | number> = {
          date: p.date,
        };
        for (const [k, v] of Object.entries(p.benchmark_dds)) {
          row[k] = v * 100;
        }
        out.push(row);
      }
    }
    return out;
  }, [data.series]);

  return (
    <div
      className={
        embedded
          ? `overflow-hidden rounded-xl border border-slate-800/90 bg-slate-950/60 ${className}`.trim()
          : `rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30 ${className}`.trim()
      }
    >
      <button
        type="button"
        onClick={() => setExpanded((prev) => !prev)}
        aria-expanded={expanded}
        aria-controls="drawdown-chart-panel"
        className={
          embedded
            ? 'flex w-full items-center justify-between gap-3 px-4 py-3 text-left transition hover:bg-slate-900/50'
            : 'flex w-full items-center justify-between gap-3 text-left transition hover:opacity-90'
        }
      >
        <div>
          <h3
            className={
              embedded
                ? 'text-xs font-semibold tracking-wide text-slate-100 uppercase'
                : 'text-sm font-semibold tracking-wide text-slate-100 uppercase'
            }
          >
            Drawdown (Underwater Curve)
          </h3>
          <p className={embedded ? 'mt-0.5 text-[11px] text-slate-400' : 'mt-0.5 text-xs text-slate-400'}>
            Peak-to-trough decline from running all-time high
          </p>
        </div>
        <span className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-slate-700/80 bg-slate-800/60 px-2.5 py-1 text-xs font-medium text-slate-300">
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
      </button>

      {expanded && (
        <div
          id="drawdown-chart-panel"
          className={
            embedded
              ? 'h-[260px] w-full border-t border-slate-800/80 bg-slate-950/35 p-4'
              : 'mt-4 h-[260px] w-full'
          }
        >
          <ResponsiveContainer width="100%" height="100%">
            <LineChart
              data={chartData}
              syncId="equity-sync"
              margin={{ top: 8, right: 12, left: 4, bottom: 4 }}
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
                stroke="#64748b"
                tick={{ fill: '#94a3b8', fontSize: 11, fontFamily: 'JetBrains Mono' }}
                width={68}
                domain={['auto', 0]}
                tickFormatter={(v: number) => `${v.toFixed(0)}%`}
              />
              <ReferenceLine y={0} stroke="#334155" />
              <Tooltip
                content={({ active, payload, label }) => (
                  <DrawdownTooltip
                    active={active}
                    payload={payload as readonly DrawdownTooltipEntry[] | undefined}
                    label={label}
                  />
                )}
              />

              {(() => {
                let customBenchIdx = 0;
                return data.entries.map((entry) => {
                  const color =
                    entry.kind === 'backtest'
                      ? entry.color
                      : benchmarkSeriesColor(entry.ticker, customBenchIdx++);
                  return hidden[entry.ticker] ? null : (
                    <Line
                      key={entry.ticker}
                      type="monotone"
                      dataKey={entry.ticker}
                      name={entry.label}
                      stroke={color}
                      strokeWidth={entry.kind === 'backtest' ? 2.2 : 1.5}
                      strokeOpacity={0.9}
                      dot={false}
                      isAnimationActive={false}
                    />
                  );
                });
              })()}
            </LineChart>
          </ResponsiveContainer>
        </div>
      )}
    </div>
  );
}
