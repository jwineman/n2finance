import { useState } from 'react';
import type { DividendPolicy, Strategy } from '../../types';
import {
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function DividendForm({ strategies, onSave }: StrategySubFormProps) {
  const [dividendPolicy, setDividendPolicy] = useState<DividendPolicy>('water_fill');

  const current: Strategy = withCanonicalName({
    kind: 'dividend_reinvestment',
    name: '',
    policy: dividendPolicy,
  });

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={current}
      previewStrategy={current}
      hasValidationError={false}
      onSave={onSave}
    >
      <div className="space-y-3">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-slate-400">Dividend Policy</span>
          <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
            <button
              type="button"
              onClick={() => setDividendPolicy('water_fill')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                dividendPolicy === 'water_fill'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Water-Fill (Default)
            </button>
            <button
              type="button"
              onClick={() => setDividendPolicy('drip')}
              className={`rounded-md px-2.5 py-1 font-medium transition ${
                dividendPolicy === 'drip'
                  ? 'bg-slate-800 text-slate-100'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              Same Equity (DRIP)
            </button>
          </div>
        </div>
        <p className="text-[11px] leading-relaxed text-slate-400">
          {dividendPolicy === 'water_fill'
            ? 'Water-fills cash dividends into underweight slices to heal portfolio drift (the system default when no dividend strategy is attached — attach explicitly to override a parent DRIP sleeve).'
            : 'Reinvests each holding\u2019s cash dividends directly back into the same paying equity (DRIP), tracking each reinvestment as a new FIFO/HIFO cost-basis tax lot without counting as a rebalance.'}
        </p>
      </div>
    </StrategyFormFrame>
  );
}
