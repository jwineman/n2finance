import { ChevronDown, Plus, X } from 'lucide-react';
import { useState, type ComponentType } from 'react';
import type { Portfolio } from '../lib/portfolioStore';
import {
  formatStrategySummary,
  portfoliosUsingStrategy,
  strategyKey,
} from '../lib/strategyStore';
import type { Strategy } from '../types';
import { DisabledTooltip } from './DisabledTooltip';
import { DcaForm } from './strategy-forms/DcaForm';
import { DividendForm } from './strategy-forms/DividendForm';
import { LeverageForm } from './strategy-forms/LeverageForm';
import { RebalanceForm } from './strategy-forms/RebalanceForm';
import { RiskParityForm } from './strategy-forms/RiskParityForm';
import type { StrategySubFormProps } from './strategy-forms/StrategyFormFrame';
import { TaxDragForm } from './strategy-forms/TaxDragForm';
import { TrendFollowingForm } from './strategy-forms/TrendFollowingForm';
import { VolTargetForm } from './strategy-forms/VolTargetForm';

interface StrategyEditorProps {
  strategies: readonly Strategy[];
  portfolios?: readonly Portfolio[];
  onSaveStrategy?: (strategy: Strategy) => void;
  onDeleteStrategy?: (targetKey: string) => void;
}

type StrategyCategory =
  | 'rebalance'
  | 'risk_parity'
  | 'trend_following'
  | 'volatility_targeting'
  | 'leverage'
  | 'dca'
  | 'dividend_reinvestment'
  | 'tax_drag';

const STRATEGY_CATEGORIES: ReadonlyArray<{ value: StrategyCategory; label: string }> = [
  { value: 'rebalance', label: 'Rebalance' },
  { value: 'risk_parity', label: 'Risk Parity' },
  { value: 'trend_following', label: 'Trend Following' },
  { value: 'volatility_targeting', label: 'Volatility Targeting' },
  { value: 'leverage', label: 'Leverage' },
  { value: 'dca', label: 'DCA (In / Out)' },
  { value: 'dividend_reinvestment', label: 'Dividends' },
  { value: 'tax_drag', label: 'Tax Drag' },
];

const STRATEGY_FORM_REGISTRY: Readonly<Record<StrategyCategory, ComponentType<StrategySubFormProps>>> = {
  rebalance: RebalanceForm,
  risk_parity: RiskParityForm,
  trend_following: TrendFollowingForm,
  volatility_targeting: VolTargetForm,
  leverage: LeverageForm,
  dca: DcaForm,
  dividend_reinvestment: DividendForm,
  tax_drag: TaxDragForm,
};

export function StrategyEditor({
  strategies,
  portfolios = [],
  onSaveStrategy,
  onDeleteStrategy,
}: StrategyEditorProps) {
  const [category, setCategory] = useState<StrategyCategory>('rebalance');
  const [formResetKey, setFormResetKey] = useState(0);

  const ActiveForm = STRATEGY_FORM_REGISTRY[category];

  const resetForm = () => {
    setCategory('rebalance');
    setFormResetKey((prev) => prev + 1);
  };

  const handleSave = (strategy: Strategy) => {
    if (!onSaveStrategy) return;
    onSaveStrategy(strategy);
    resetForm();
  };

  return (
    <div className="rounded-2xl border border-slate-800/90 bg-slate-900/75 p-5 shadow-xl shadow-black/30 backdrop-blur">
      <div className="mb-5 flex flex-wrap items-start justify-between gap-3 border-b border-slate-800/80 pb-4">
        <div className="min-w-0 flex-1">
          <h2 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
            Strategies
          </h2>
          <p className="mt-0.5 text-xs text-slate-400">
            Create reusable Rebalance, Risk Parity, Trend Following, Vol Targeting, Leverage,
            Dividends, Tax Drag, or DCA strategies and attach them to any portfolio on the Backtest
            page.
          </p>
        </div>
        <button
          type="button"
          onClick={resetForm}
          className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-xl bg-emerald-500 px-3.5 py-2 text-xs font-semibold text-slate-950 shadow-lg shadow-emerald-500/20 transition hover:bg-emerald-400 active:scale-[0.99]"
        >
          <Plus className="h-4 w-4 stroke-[2.5]" aria-hidden="true" />
          Create Strategy
        </button>
      </div>

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]">
        {/* Left: Saved Reusable Strategies */}
        <div className="min-w-0 space-y-3 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="flex items-center justify-between">
            <h3 className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
              Saved Strategies ({strategies.length})
            </h3>
            <span className="text-[11px] text-slate-500">Attach on Backtest page</span>
          </div>

          {strategies.length === 0 ? (
            <p className="rounded-lg border border-dashed border-slate-800 px-4 py-6 text-center text-xs text-slate-500">
              No saved strategies yet. Create Rebalance, Risk Parity, Trend Following, Vol
              Targeting, Leverage, Dividends, Tax Drag, or DCA rules on the right, then attach them
              to any portfolio or sub-portfolio.
            </p>
          ) : (
            <div className="space-y-2">
              {strategies.map((strategy) => {
                const key = strategyKey(strategy);
                const usedBy = portfoliosUsingStrategy(portfolios, key);
                const isInUse = usedBy.length > 0;
                const deleteDisabledReason = isInUse
                  ? `Cannot delete — used by ${usedBy.map((p) => p.name).join(', ')}`
                  : null;
                return (
                  <div
                    key={key}
                    className="flex items-center justify-between gap-2 rounded-xl border border-slate-800/90 bg-slate-900/70 px-3 py-2.5"
                  >
                    <div className="min-w-0">
                      <div className="truncate font-mono text-xs font-semibold text-slate-100">
                        {strategy.name}
                      </div>
                      <div className="mt-0.5 font-mono text-[11px] text-slate-400">
                        {formatStrategySummary(strategy)}
                      </div>
                      {isInUse && (
                        <div className="mt-1 truncate text-[10px] text-slate-500">
                          Used by: {usedBy.map((p) => p.name).join(', ')}
                        </div>
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      {onDeleteStrategy && (
                        <DisabledTooltip reason={deleteDisabledReason} align="right">
                          <button
                            type="button"
                            disabled={isInUse}
                            onClick={() => onDeleteStrategy(key)}
                            aria-label={`Delete ${strategy.name}`}
                            title={
                              deleteDisabledReason ?? `Remove ${strategy.name} from local storage`
                            }
                            className="rounded-lg p-1.5 text-slate-500 transition hover:bg-rose-500/15 hover:text-rose-300 disabled:cursor-not-allowed disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-slate-500"
                          >
                            <X className="h-3.5 w-3.5" />
                          </button>
                        </DisabledTooltip>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        {/* Right: Create Strategy Form */}
        <div className="min-w-0 space-y-4 rounded-xl border border-slate-800/80 bg-slate-950/40 p-4">
          <div className="space-y-2.5">
            <div>
              <h3 className="text-xs font-semibold tracking-wider text-slate-200 uppercase">
                Create Strategy
              </h3>
              <p className="mt-0.5 text-[11px] text-slate-400">
                Define reusable rules to rebalance, weight by risk parity, follow trends, target
                volatility, apply leverage, handle dividends, model tax drag, or schedule cashflows.
              </p>
            </div>
            <div>
              <label
                htmlFor="strategy-type-select"
                className="block text-[11px] font-medium tracking-wider text-slate-400 uppercase"
              >
                Strategy Type
              </label>
              <div className="relative mt-1.5">
                <select
                  id="strategy-type-select"
                  value={category}
                  onChange={(e) => setCategory(e.target.value as StrategyCategory)}
                  className="w-full appearance-none rounded-xl border border-slate-700/80 bg-slate-950 py-2 pr-9 pl-3 text-xs font-medium text-slate-100 focus:border-emerald-500 focus:ring-1 focus:ring-emerald-500 focus:outline-none"
                >
                  {STRATEGY_CATEGORIES.map((option) => (
                    <option key={option.value} value={option.value}>
                      {option.label}
                    </option>
                  ))}
                </select>
                <ChevronDown
                  className="pointer-events-none absolute top-1/2 right-3 h-4 w-4 -translate-y-1/2 text-slate-400"
                  aria-hidden="true"
                />
              </div>
            </div>
          </div>

          <ActiveForm
            key={`${category}-${formResetKey}`}
            strategies={strategies}
            onSave={handleSave}
          />
        </div>
      </div>
    </div>
  );
}
