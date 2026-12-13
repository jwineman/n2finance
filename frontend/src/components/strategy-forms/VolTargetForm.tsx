import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import { MAX_VOL_LOOKBACK_DAYS, MIN_VOL_LOOKBACK_DAYS } from '../../lib/strategyStore';
import type { Strategy, TrendRebalanceFreq, VolTargetMode } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function VolTargetForm({ strategies, onSave }: StrategySubFormProps) {
  const [targetVolPct, setTargetVolPct] = useState('');
  const [vtVolLookback, setVtVolLookback] = useState('');
  const [vtTargetMode, setVtTargetMode] = useState<VolTargetMode>('breadth_scaled');
  const [vtFrequency, setVtFrequency] = useState<TrendRebalanceFreq>('weekly');

  const targetVolNum = Number.parseFloat(targetVolPct);
  const vtVolNum = Number.parseInt(vtVolLookback, 10);
  const isTargetVolValid = Number.isFinite(targetVolNum) && targetVolNum > 0 && targetVolNum <= 100;
  const isVtLookbackValid =
    Number.isInteger(vtVolNum) &&
    vtVolNum >= MIN_VOL_LOOKBACK_DAYS &&
    vtVolNum <= MAX_VOL_LOOKBACK_DAYS;
  const showVolTargetError =
    (targetVolPct.trim().length > 0 && !isTargetVolValid) ||
    (vtVolLookback.trim().length > 0 && !isVtLookbackValid);

  const build = (useDefaults: boolean): Strategy | null => {
    const targetVol = resolveNumericField(
      targetVolPct,
      targetVolNum,
      isTargetVolValid,
      15,
      useDefaults
    );
    const lookback = resolveNumericField(
      vtVolLookback,
      vtVolNum,
      isVtLookbackValid,
      63,
      useDefaults
    );
    if (targetVol === null || lookback === null) return null;
    return withCanonicalName({
      kind: 'volatility_targeting',
      name: '',
      target_vol_pct: targetVol,
      vol_lookback_days: lookback,
      target_mode: vtTargetMode,
      check_frequency: vtFrequency,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showVolTargetError}
      onSave={onSave}
    >
      <div className="space-y-3">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <div>
            <label htmlFor="vt-target-vol" className="block text-[11px] font-medium text-slate-400">
              Target Volatility (%)
            </label>
            <input
              id="vt-target-vol"
              type="number"
              min="1"
              max="100"
              step="0.5"
              placeholder="15"
              value={targetVolPct}
              onChange={(e) => setTargetVolPct(e.target.value)}
              className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
            />
          </div>
          <div>
            <label
              htmlFor="vt-vol-lookback"
              className="block text-[11px] font-medium text-slate-400"
            >
              Vol Lookback (days)
            </label>
            <input
              id="vt-vol-lookback"
              type="number"
              min="5"
              max="504"
              placeholder="63"
              value={vtVolLookback}
              onChange={(e) => setVtVolLookback(e.target.value)}
              className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
            />
          </div>
          <div>
            <label htmlFor="vt-check-freq" className="block text-[11px] font-medium text-slate-400">
              Check Cadence
            </label>
            <div className="relative mt-1">
              <select
                id="vt-check-freq"
                value={vtFrequency}
                onChange={(e) => setVtFrequency(e.target.value as TrendRebalanceFreq)}
                className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
              >
                <option value="daily">Daily</option>
                <option value="weekly">Weekly</option>
                <option value="monthly">Monthly</option>
              </select>
              <ChevronDown
                className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                aria-hidden="true"
              />
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-slate-400">Target Mode</span>
          <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
            <button
              type="button"
              onClick={() => setVtTargetMode('breadth_scaled')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                vtTargetMode === 'breadth_scaled'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Breadth-Scaled
            </button>
            <button
              type="button"
              onClick={() => setVtTargetMode('fixed')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                vtTargetMode === 'fixed'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Fixed
            </button>
          </div>
        </div>
        <p className="text-[11px] leading-relaxed text-slate-500">
          {vtTargetMode === 'breadth_scaled'
            ? 'Scales your volatility target down proportionally when upstream strategies (like Trend Following) move assets into cash, so idle risk budget is not concentrated into remaining holdings. Unlevered ≤ 1x on its own; pair with Leverage (Max Leverage) for margin.'
            : 'Always targets the full portfolio volatility across whichever holdings remain active. Unlevered ≤ 1x on its own; pair with Leverage (Max Leverage) for margin.'}
        </p>
        {showVolTargetError && (
          <p className="text-xs text-amber-400">
            Target vol must be 0–100% and lookback 5–504 trading days.
          </p>
        )}
      </div>
    </StrategyFormFrame>
  );
}
