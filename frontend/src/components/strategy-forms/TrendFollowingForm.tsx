import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import { normalizeTickerSymbol } from '../../lib/tickerSymbol';
import type { Strategy, TrendRebalanceFreq } from '../../types';
import { TickerAutocomplete } from '../TickerAutocomplete';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function TrendFollowingForm({ strategies, onSave }: StrategySubFormProps) {
  const [fastDays, setFastDays] = useState('');
  const [slowDays, setSlowDays] = useState('');
  const [checkFrequency, setCheckFrequency] = useState<TrendRebalanceFreq>('weekly');
  const [cashTicker, setCashTicker] = useState('');

  const fastNum = Number.parseInt(fastDays, 10);
  const slowNum = Number.parseInt(slowDays, 10);
  const isFastDaysValid = Number.isInteger(fastNum) && fastNum > 0;
  const isSlowDaysValid = Number.isInteger(slowNum) && slowNum > 0 && slowNum <= 2520;
  const isTrendValid = isFastDaysValid && isSlowDaysValid && slowNum > fastNum;
  const showTrendError =
    (fastDays.trim().length > 0 && !isFastDaysValid) ||
    (slowDays.trim().length > 0 && !isSlowDaysValid) ||
    (fastDays.trim().length > 0 && slowDays.trim().length > 0 && !isTrendValid);

  const build = (useDefaults: boolean): Strategy | null => {
    const fast = resolveNumericField(fastDays, fastNum, isFastDaysValid, 21, useDefaults);
    const slow = resolveNumericField(slowDays, slowNum, isSlowDaysValid, 126, useDefaults);
    if (fast === null || slow === null || slow <= fast) return null;
    const cleanCash = normalizeTickerSymbol(cashTicker);
    return withCanonicalName({
      kind: 'trend_following',
      name: '',
      fast_lookback_days: fast,
      slow_lookback_days: slow,
      check_frequency: checkFrequency,
      cash_ticker: cleanCash.length > 0 ? cleanCash : null,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showTrendError}
      onSave={onSave}
    >
      <div className="grid grid-cols-2 gap-3">
        <div>
          <label htmlFor="trend-fast-days" className="block text-[11px] font-medium text-slate-400">
            Fast Lookback (days)
          </label>
          <input
            id="trend-fast-days"
            type="number"
            min="1"
            max="500"
            placeholder="21"
            value={fastDays}
            onChange={(e) => setFastDays(e.target.value)}
            className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
          />
        </div>
        <div>
          <label htmlFor="trend-slow-days" className="block text-[11px] font-medium text-slate-400">
            Slow Lookback (days)
          </label>
          <input
            id="trend-slow-days"
            type="number"
            min="2"
            max="2520"
            placeholder="126"
            value={slowDays}
            onChange={(e) => setSlowDays(e.target.value)}
            className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
          />
        </div>
        <div>
          <label
            htmlFor="trend-check-freq"
            className="block text-[11px] font-medium text-slate-400"
          >
            Check Cadence
          </label>
          <div className="relative mt-1">
            <select
              id="trend-check-freq"
              value={checkFrequency}
              onChange={(e) => setCheckFrequency(e.target.value as TrendRebalanceFreq)}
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
        <div>
          <label
            htmlFor="trend-cash-ticker"
            className="block text-[11px] font-medium text-slate-400"
          >
            Off-Trend Ticker (optional)
          </label>
          <TickerAutocomplete
            id="trend-cash-ticker"
            value={cashTicker}
            onChange={setCashTicker}
            placeholder="Blank = Cash (Risk-Free Rate)"
            className="mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:font-sans placeholder:normal-case placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
          />
        </div>
        {showTrendError && (
          <p className="col-span-2 text-xs text-amber-400">
            Fast lookback must be positive and shorter than slow lookback.
          </p>
        )}
      </div>
    </StrategyFormFrame>
  );
}
