import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import type { RebalanceCadence, Strategy } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

type RebalanceMode = 'drift_band' | 'time_based';

export function RebalanceForm({ strategies, onSave }: StrategySubFormProps) {
  const [rebalanceMode, setRebalanceMode] = useState<RebalanceMode>('drift_band');
  const [driftThresholdPct, setDriftThresholdPct] = useState('');
  const [cadence, setCadence] = useState<RebalanceCadence>('monthly');

  const driftNum = Number.parseFloat(driftThresholdPct);
  const isDriftValid = Number.isFinite(driftNum) && driftNum >= 0.1 && driftNum < 100;
  const showDriftError = driftThresholdPct.trim().length > 0 && !isDriftValid;

  const build = (useDefaults: boolean): Strategy | null => {
    if (rebalanceMode === 'drift_band') {
      const threshold = resolveNumericField(
        driftThresholdPct,
        driftNum,
        isDriftValid,
        3,
        useDefaults
      );
      if (threshold === null) return null;
      return withCanonicalName({
        kind: 'drift_band_rebalance',
        name: '',
        threshold_pct: threshold,
      });
    }
    return withCanonicalName({
      kind: 'time_based_rebalance',
      name: '',
      schedule: { mode: 'calendar', cadence },
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={rebalanceMode === 'drift_band' && showDriftError}
      onSave={onSave}
    >
      <div className="space-y-3">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-slate-400">Rebalance Trigger</span>
          <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
            <button
              type="button"
              onClick={() => setRebalanceMode('drift_band')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                rebalanceMode === 'drift_band'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Drift Band
            </button>
            <button
              type="button"
              onClick={() => setRebalanceMode('time_based')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                rebalanceMode === 'time_based'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Time-Based
            </button>
          </div>
        </div>

        {rebalanceMode === 'drift_band' ? (
          <div className="space-y-2">
            <label
              htmlFor="drift-threshold-input"
              className="block text-[11px] font-medium text-slate-400"
            >
              Drift Threshold (±%)
            </label>
            <div className="relative max-w-[160px]">
              <span className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 font-mono text-xs text-slate-500">
                ±
              </span>
              <input
                id="drift-threshold-input"
                type="number"
                min="0.1"
                max="99"
                step="0.5"
                placeholder="3"
                value={driftThresholdPct}
                onChange={(e) => setDriftThresholdPct(e.target.value)}
                className="tabular-nums w-full rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-7 pl-6 text-right font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
              />
              <span className="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-xs text-slate-500">
                %
              </span>
            </div>
            <p className="text-[11px] text-slate-500">
              Rebalances whenever any holding drifts outside ±band from its target weight.
            </p>
            {showDriftError && (
              <p className="text-xs text-amber-400">
                Drift threshold must be between 0.1% and 100%.
              </p>
            )}
          </div>
        ) : (
          <div className="space-y-2">
            <label
              htmlFor="time-rebalance-cadence"
              className="block text-[11px] font-medium text-slate-400"
            >
              Rebalance Cadence
            </label>
            <div className="relative max-w-[200px]">
              <select
                id="time-rebalance-cadence"
                value={cadence}
                onChange={(e) => setCadence(e.target.value as RebalanceCadence)}
                className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
              >
                <option value="daily">Daily</option>
                <option value="monthly">Monthly</option>
                <option value="quarterly">Quarterly</option>
                <option value="yearly">Yearly</option>
              </select>
              <ChevronDown
                className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                aria-hidden="true"
              />
            </div>
            <p className="text-[11px] text-slate-500">
              Automatically rebalances on the selected calendar schedule.
            </p>
          </div>
        )}
      </div>
    </StrategyFormFrame>
  );
}
