import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import { MAX_VOL_LOOKBACK_DAYS, MIN_VOL_LOOKBACK_DAYS } from '../../lib/strategyStore';
import type { Strategy, TrendRebalanceFreq } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function RiskParityForm({ strategies, onSave }: StrategySubFormProps) {
  const [rpVolLookback, setRpVolLookback] = useState('');
  const [rpFrequency, setRpFrequency] = useState<TrendRebalanceFreq>('weekly');

  const rpVolNum = Number.parseInt(rpVolLookback, 10);
  const isRiskParityValid =
    Number.isInteger(rpVolNum) &&
    rpVolNum >= MIN_VOL_LOOKBACK_DAYS &&
    rpVolNum <= MAX_VOL_LOOKBACK_DAYS;
  const showRiskParityError = rpVolLookback.trim().length > 0 && !isRiskParityValid;

  const build = (useDefaults: boolean): Strategy | null => {
    const lookback = resolveNumericField(
      rpVolLookback,
      rpVolNum,
      isRiskParityValid,
      63,
      useDefaults
    );
    if (lookback === null) return null;
    return withCanonicalName({
      kind: 'risk_parity',
      name: '',
      vol_lookback_days: lookback,
      check_frequency: rpFrequency,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showRiskParityError}
      onSave={onSave}
    >
      <div className="space-y-3">
        <div className="grid grid-cols-2 gap-3">
          <div>
            <label
              htmlFor="rp-vol-lookback"
              className="block text-[11px] font-medium text-slate-400"
            >
              Vol Lookback (days)
            </label>
            <input
              id="rp-vol-lookback"
              type="number"
              min={MIN_VOL_LOOKBACK_DAYS}
              max={MAX_VOL_LOOKBACK_DAYS}
              placeholder="63"
              value={rpVolLookback}
              onChange={(e) => setRpVolLookback(e.target.value)}
              className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
            />
          </div>
          <div>
            <label htmlFor="rp-check-freq" className="block text-[11px] font-medium text-slate-400">
              Check Cadence
            </label>
            <div className="relative mt-1">
              <select
                id="rp-check-freq"
                value={rpFrequency}
                onChange={(e) => setRpFrequency(e.target.value as TrendRebalanceFreq)}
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
        <p className="text-[11px] text-slate-500">
          Dynamically weights holdings inversely to their trailing realized volatility (1/σ) so each
          asset contributes balanced risk. Composes cleanly before Trend Following.
        </p>
        {showRiskParityError && (
          <p className="text-xs text-amber-400">
            Volatility lookback must be between {MIN_VOL_LOOKBACK_DAYS} and {MAX_VOL_LOOKBACK_DAYS}{' '}
            trading days.
          </p>
        )}
      </div>
    </StrategyFormFrame>
  );
}
