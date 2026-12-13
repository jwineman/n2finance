import { Activity, ChevronDown, ChevronUp, Layers } from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  Area,
  AreaChart,
  CartesianGrid,
  ReferenceLine,
  ResponsiveContainer,
  Tooltip,
  XAxis,
  YAxis,
} from 'recharts';
import type { StrategyTelemetryPoint } from '../types';

interface ExposureAllocationSectionProps {
  portfolioLabel: string;
  telemetry: readonly StrategyTelemetryPoint[];
  chartDates: readonly string[];
  showLeverage?: boolean;
  showWeights?: boolean;
  expanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  highlightedStrategy?: 'vol_targeting' | 'risk_parity' | null;
  className?: string;
}

const WEIGHT_COLORS = [
  '#10b981', // emerald
  '#38bdf8', // sky
  '#a855f7', // purple
  '#f59e0b', // amber
  '#f43f5e', // rose
  '#14b8a6', // teal
  '#818cf8', // indigo
  '#fb923c', // orange
];
const CASH_COLOR = '#475569';

interface AlignedRow {
  date: string;
  gross_exposure_pct: number;
  [ticker: string]: string | number;
}

export function ExposureAllocationSection({
  portfolioLabel,
  telemetry,
  chartDates,
  showLeverage = true,
  showWeights = true,
  expanded,
  onExpandedChange,
  highlightedStrategy = null,
  className = '',
}: ExposureAllocationSectionProps) {
  const [uncontrolledExpanded, setUncontrolledExpanded] = useState(false);

  const { rows, weightKeys, maxExposurePct, avgExposurePct } = useMemo(() => {
    if (telemetry.length === 0 || chartDates.length === 0) {
      return {
        rows: [] as AlignedRow[],
        weightKeys: [] as string[],
        maxExposurePct: 100,
        avgExposurePct: 100,
      };
    }

    const keySet = new Set<string>();
    for (const pt of telemetry) {
      for (const k of Object.keys(pt.weights ?? {})) {
        if (k !== 'CASH') keySet.add(k);
      }
    }
    const sortedTickers = [...keySet].sort();
    const hasPositiveCash = telemetry.some((pt) => (pt.weights?.CASH ?? 0) > 0.05);
    const keys = hasPositiveCash ? [...sortedTickers, 'CASH'] : sortedTickers;

    const aligned: AlignedRow[] = [];
    let tIdx = 0;
    let maxExp = 0;
    let sumExp = 0;

    for (const date of chartDates) {
      while (tIdx + 1 < telemetry.length && telemetry[tIdx + 1].date <= date) {
        tIdx += 1;
      }
      const pt = telemetry[tIdx];
      const exp = Math.max(0, pt.gross_exposure_pct);
      if (exp > maxExp) maxExp = exp;
      sumExp += exp;

      const row: AlignedRow = {
        date,
        gross_exposure_pct: exp,
      };

      const rawWeights = pt.weights ?? {};
      let posSum = 0;
      for (const k of keys) {
        posSum += Math.max(0, rawWeights[k] ?? 0);
      }
      for (const k of keys) {
        const val = Math.max(0, rawWeights[k] ?? 0);
        row[k] = posSum > 0.05 ? Number(((val / posSum) * 100).toFixed(1)) : 0;
      }

      aligned.push(row);
    }

    return {
      rows: aligned,
      weightKeys: keys,
      maxExposurePct: maxExp,
      avgExposurePct: aligned.length > 0 ? sumExp / aligned.length : 100,
    };
  }, [telemetry, chartDates]);

  const hasApplicableCharts = (showLeverage || showWeights) && rows.length > 0;
  const isExpanded = hasApplicableCharts && (expanded ?? uncontrolledExpanded);
  const disabledReason =
    'Requires Volatility Targeting, Leverage, or Risk Parity strategy on the selected backtest';

  const handleToggle = () => {
    if (!hasApplicableCharts) return;
    const next = !isExpanded;
    if (onExpandedChange) {
      onExpandedChange(next);
    } else {
      setUncontrolledExpanded(next);
    }
  };

  const yMaxLeverage = Math.max(120, Math.ceil(maxExposurePct / 25) * 25);

  const grossExposurePanel = (
    <div
      className={
        highlightedStrategy === 'vol_targeting'
          ? 'rounded-xl border border-sky-500/40 bg-sky-500/5 p-3'
          : ''
      }
    >
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Activity className="h-3.5 w-3.5 text-sky-400" aria-hidden="true" />
          <span className="text-xs font-semibold tracking-wide text-slate-200 uppercase">
            Gross Exposure &amp; Leverage
          </span>
          {highlightedStrategy === 'vol_targeting' && (
            <span className="rounded-full border border-sky-500/40 bg-sky-500/15 px-2 py-0.5 font-mono text-[10px] font-medium text-sky-200">
              Vol Target filter
            </span>
          )}
        </div>
        <span className="font-mono text-[11px] text-slate-400">
          100% = fully invested · &gt;100% = margin leverage · &lt;100% = cash buffer
        </span>
      </div>
      <div className="h-[165px] w-full">
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart
            data={rows}
            syncId="equity-sync"
            margin={{ top: 8, right: 12, left: 4, bottom: 2 }}
          >
            <CartesianGrid stroke="#1e293b" strokeDasharray="3 3" vertical={false} />
            <XAxis
              dataKey="date"
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 10, fontFamily: 'JetBrains Mono' }}
              minTickGap={48}
              tickFormatter={(v: string) => v.slice(0, 7)}
            />
            <YAxis
              domain={[0, yMaxLeverage]}
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 10, fontFamily: 'JetBrains Mono' }}
              width={68}
              tickFormatter={(v: number) => `${Number(v.toFixed(1))}%`}
            />
            <Tooltip
              contentStyle={{
                backgroundColor: 'rgba(2, 6, 23, 0.95)',
                borderColor: 'rgba(51, 65, 85, 0.9)',
                borderRadius: '0.75rem',
                fontSize: '11px',
                fontFamily: 'JetBrains Mono',
              }}
              formatter={(value: unknown) => {
                const num = Number(value);
                const mult = (num / 100).toFixed(2);
                const note =
                  num > 100.5
                    ? ` (${(num - 100).toFixed(0)}% margin)`
                    : num < 99.5
                      ? ` (${(100 - num).toFixed(0)}% cash)`
                      : '';
                return [`${num.toFixed(1)}% · ${mult}x${note}`, 'Gross Exposure'];
              }}
            />
            <ReferenceLine
              y={100}
              stroke="#f59e0b"
              strokeDasharray="4 4"
              strokeOpacity={0.75}
              label={{
                value: '100% (1x)',
                position: 'insideTopRight',
                fill: '#fbbf24',
                fontSize: 10,
                fontFamily: 'JetBrains Mono',
              }}
            />
            <Area
              type="stepAfter"
              dataKey="gross_exposure_pct"
              name="Gross Exposure"
              stroke="#38bdf8"
              strokeWidth={1.75}
              fill="#38bdf8"
              fillOpacity={0.18}
              isAnimationActive={false}
            />
          </AreaChart>
        </ResponsiveContainer>
      </div>
    </div>
  );

  const weightsPanel = (
    <div
      className={
        highlightedStrategy === 'risk_parity'
          ? 'rounded-xl border border-emerald-500/40 bg-emerald-500/5 p-3'
          : ''
      }
    >
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Layers className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
          <span className="text-xs font-semibold tracking-wide text-slate-200 uppercase">
            Portfolio Weights Over Time
          </span>
          {highlightedStrategy === 'risk_parity' && (
            <span className="rounded-full border border-emerald-500/40 bg-emerald-500/15 px-2 py-0.5 font-mono text-[10px] font-medium text-emerald-200">
              Risk Parity filter
            </span>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2 font-mono text-[10px] text-slate-300">
          {weightKeys.map((k, idx) => (
            <span key={k} className="inline-flex items-center gap-1">
              <span
                className="h-2 w-2 rounded-full"
                style={{
                  backgroundColor:
                    k === 'CASH' ? CASH_COLOR : WEIGHT_COLORS[idx % WEIGHT_COLORS.length],
                }}
              />
              {k}
            </span>
          ))}
        </div>
      </div>
      <div className="h-[185px] w-full">
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart
            data={rows}
            syncId="equity-sync"
            margin={{ top: 8, right: 12, left: 4, bottom: 2 }}
          >
            <CartesianGrid stroke="#1e293b" strokeDasharray="3 3" vertical={false} />
            <XAxis
              dataKey="date"
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 10, fontFamily: 'JetBrains Mono' }}
              minTickGap={48}
              tickFormatter={(v: string) => v.slice(0, 7)}
            />
            <YAxis
              domain={[0, 100]}
              stroke="#64748b"
              tick={{ fill: '#94a3b8', fontSize: 10, fontFamily: 'JetBrains Mono' }}
              width={68}
              tickFormatter={(v: number) => `${Number(v.toFixed(1))}%`}
            />
            <Tooltip
              contentStyle={{
                backgroundColor: 'rgba(2, 6, 23, 0.95)',
                borderColor: 'rgba(51, 65, 85, 0.9)',
                borderRadius: '0.75rem',
                fontSize: '11px',
                fontFamily: 'JetBrains Mono',
              }}
              formatter={(value: unknown, name: unknown) => [
                `${Number(value).toFixed(1)}%`,
                String(name),
              ]}
            />
            {weightKeys.map((k, idx) => {
              const color = k === 'CASH' ? CASH_COLOR : WEIGHT_COLORS[idx % WEIGHT_COLORS.length];
              return (
                <Area
                  key={k}
                  type="stepAfter"
                  dataKey={k}
                  name={k}
                  stackId="weights"
                  stroke={color}
                  strokeWidth={1}
                  fill={color}
                  fillOpacity={k === 'CASH' ? 0.35 : 0.65}
                  isAnimationActive={false}
                />
              );
            })}
          </AreaChart>
        </ResponsiveContainer>
      </div>
    </div>
  );

  return (
    <section
      aria-label="Exposure & Allocation"
      className={`overflow-hidden rounded-xl border border-slate-800/90 bg-slate-950/60 ${className}`.trim()}
    >
      <button
        type="button"
        disabled={!hasApplicableCharts}
        onClick={handleToggle}
        aria-expanded={isExpanded}
        aria-controls="exposure-allocation-panel"
        title={!hasApplicableCharts ? disabledReason : undefined}
        className={`flex w-full flex-wrap items-center justify-between gap-2 px-4 py-3 text-left transition ${
          hasApplicableCharts
            ? 'cursor-pointer hover:bg-slate-900/50'
            : 'cursor-not-allowed opacity-75'
        }`}
      >
        <div className="flex items-center gap-2">
          <Layers
            className={`h-4 w-4 ${hasApplicableCharts ? 'text-sky-400' : 'text-slate-600'}`}
            aria-hidden="true"
          />
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <h4
                className={`text-xs font-semibold tracking-wide uppercase ${
                  hasApplicableCharts ? 'text-slate-100' : 'text-slate-400'
                }`}
              >
                Exposure &amp; Allocation
              </h4>
              <span
                className={`rounded-md border px-2 py-0.5 font-mono text-[10px] font-medium ${
                  hasApplicableCharts
                    ? 'border-slate-700/80 bg-slate-900/90 text-emerald-300'
                    : 'border-slate-800 bg-slate-900/60 text-slate-500'
                }`}
              >
                {portfolioLabel}
              </span>
            </div>
            <p className="mt-0.5 text-[11px] text-slate-400">
              {!hasApplicableCharts ? (
                <span className="text-slate-500">
                  Requires Volatility Targeting, Leverage, or Risk Parity strategy
                </span>
              ) : showLeverage && showWeights ? (
                'Gross leverage (Vol Targeting / Leverage) and dynamic asset weights (Risk Parity) over time'
              ) : showLeverage ? (
                'Gross leverage and cash buffer (Vol Targeting / Leverage) over time'
              ) : (
                'Dynamic asset weights (Risk Parity) over time'
              )}
            </p>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {hasApplicableCharts && showLeverage && (
            <>
              <span className="rounded-full border border-slate-700 bg-slate-900/80 px-2.5 py-0.5 font-mono text-[11px] text-slate-300">
                Avg: {avgExposurePct.toFixed(0)}%
              </span>
              <span
                className={`rounded-full border px-2.5 py-0.5 font-mono text-[11px] ${
                  maxExposurePct > 105
                    ? 'border-amber-500/35 bg-amber-500/10 text-amber-200'
                    : 'border-slate-700 bg-slate-900/80 text-slate-300'
                }`}
              >
                Peak: {maxExposurePct.toFixed(0)}% ({(maxExposurePct / 100).toFixed(2)}x)
              </span>
            </>
          )}
          <span
            className={`inline-flex items-center gap-1 rounded-lg border px-2.5 py-1 text-xs font-medium ${
              hasApplicableCharts
                ? 'border-slate-700/80 bg-slate-800/60 text-slate-300'
                : 'border-slate-800/90 bg-slate-900/60 text-slate-600'
            }`}
          >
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
        </div>
      </button>

      {isExpanded && (
        <div
          id="exposure-allocation-panel"
          className="space-y-4 border-t border-slate-800/80 bg-slate-950/35 p-4"
        >
          {showLeverage && showWeights ? (
            highlightedStrategy === 'risk_parity' ? (
              <>
                {weightsPanel}
                <div className="border-t border-slate-800/70 pt-4">{grossExposurePanel}</div>
              </>
            ) : (
              <>
                {grossExposurePanel}
                <div className="border-t border-slate-800/70 pt-4">{weightsPanel}</div>
              </>
            )
          ) : showLeverage ? (
            grossExposurePanel
          ) : (
            weightsPanel
          )}
        </div>
      )}
    </section>
  );
}
