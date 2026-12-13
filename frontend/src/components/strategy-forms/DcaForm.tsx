import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import type { CashFlowDirection, DcaFrequency, Strategy } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function DcaForm({ strategies, onSave }: StrategySubFormProps) {
  const [direction, setDirection] = useState<CashFlowDirection>('contribute');
  const [amount, setAmount] = useState('');
  const [dcaFrequency, setDcaFrequency] = useState<DcaFrequency>('monthly');

  const amountNum = Number.parseFloat(amount);
  const isDcaValid = Number.isFinite(amountNum) && amountNum > 0;
  const showDcaError = amount.trim().length > 0 && !isDcaValid;

  const build = (useDefaults: boolean): Strategy | null => {
    const amt = resolveNumericField(amount, amountNum, isDcaValid, 500, useDefaults);
    if (amt === null) return null;
    return withCanonicalName({
      kind: 'dca',
      name: '',
      direction,
      amount: amt,
      frequency: dcaFrequency,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showDcaError}
      onSave={onSave}
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <div>
          <label htmlFor="dca-direction" className="block text-[11px] font-medium text-slate-400">
            Direction
          </label>
          <div className="relative mt-1">
            <select
              id="dca-direction"
              value={direction}
              onChange={(e) => setDirection(e.target.value as CashFlowDirection)}
              className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
            >
              <option value="contribute">Contribute (In)</option>
              <option value="withdraw">Withdraw (Out)</option>
            </select>
            <ChevronDown
              className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
              aria-hidden="true"
            />
          </div>
        </div>
        <div>
          <label htmlFor="dca-amount" className="block text-[11px] font-medium text-slate-400">
            Amount ($)
          </label>
          <input
            id="dca-amount"
            type="number"
            min="1"
            step="50"
            placeholder="500"
            value={amount}
            onChange={(e) => setAmount(e.target.value)}
            className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
          />
        </div>
        <div>
          <label htmlFor="dca-frequency" className="block text-[11px] font-medium text-slate-400">
            Frequency
          </label>
          <div className="relative mt-1">
            <select
              id="dca-frequency"
              value={dcaFrequency}
              onChange={(e) => setDcaFrequency(e.target.value as DcaFrequency)}
              className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
            >
              <option value="weekly">Weekly</option>
              <option value="biweekly">Biweekly</option>
              <option value="monthly">Monthly</option>
              <option value="quarterly">Quarterly</option>
            </select>
            <ChevronDown
              className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
              aria-hidden="true"
            />
          </div>
        </div>
        {showDcaError && (
          <p className="text-xs text-amber-400 sm:col-span-3">Amount must be greater than $0.</p>
        )}
      </div>
    </StrategyFormFrame>
  );
}
