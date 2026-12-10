import { Check, ChevronDown, Plus, X } from 'lucide-react';
import { useState } from 'react';
import type { Portfolio } from '../lib/portfolioStore';
import {
  formatStrategyName,
  formatStrategySummary,
  portfoliosUsingStrategy,
  strategyKey,
} from '../lib/strategyStore';
import type {
  CashFlowDirection,
  DcaFrequency,
  DividendPolicy,
  RebalanceCadence,
  Strategy,
  TrendRebalanceFreq,
} from '../types';
import { DisabledTooltip } from './DisabledTooltip';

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
  | 'dca'
  | 'dividend_reinvestment';
type RebalanceMode = 'drift_band' | 'time_based';

const STRATEGY_CATEGORIES: ReadonlyArray<{ value: StrategyCategory; label: string }> = [
  { value: 'rebalance', label: 'Rebalance' },
  { value: 'risk_parity', label: 'Risk Parity' },
  { value: 'trend_following', label: 'Trend Following' },
  { value: 'volatility_targeting', label: 'Volatility Targeting' },
  { value: 'dca', label: 'DCA (In / Out)' },
  { value: 'dividend_reinvestment', label: 'Dividends' },
];

export function StrategyEditor({
  strategies,
  portfolios = [],
  onSaveStrategy,
  onDeleteStrategy,
}: StrategyEditorProps) {
  const [category, setCategory] = useState<StrategyCategory>('rebalance');
  const [rebalanceMode, setRebalanceMode] = useState<RebalanceMode>('drift_band');

  // Rebalance fields
  const [driftThresholdPct, setDriftThresholdPct] = useState('');
  const [cadence, setCadence] = useState<RebalanceCadence>('monthly');

  // Risk Parity fields
  const [rpVolLookback, setRpVolLookback] = useState('');
  const [rpFrequency, setRpFrequency] = useState<TrendRebalanceFreq>('weekly');

  // Trend Following fields
  const [fastDays, setFastDays] = useState('');
  const [slowDays, setSlowDays] = useState('');
  const [checkFrequency, setCheckFrequency] = useState<TrendRebalanceFreq>('weekly');
  const [cashTicker, setCashTicker] = useState('');

  // Volatility Targeting fields
  const [targetVolPct, setTargetVolPct] = useState('');
  const [vtVolLookback, setVtVolLookback] = useState('');
  const [maxLeverage, setMaxLeverage] = useState('');
  const [scaleByBreadth, setScaleByBreadth] = useState(true);
  const [vtFrequency, setVtFrequency] = useState<TrendRebalanceFreq>('weekly');

  // DCA fields
  const [direction, setDirection] = useState<CashFlowDirection>('contribute');
  const [amount, setAmount] = useState('');
  const [dcaFrequency, setDcaFrequency] = useState<DcaFrequency>('monthly');

  // Dividend handling fields
  const [dividendPolicy, setDividendPolicy] = useState<DividendPolicy>('water_fill');

  const driftNum = Number.parseFloat(driftThresholdPct);
  const rpVolNum = Number.parseInt(rpVolLookback, 10);
  const fastNum = Number.parseInt(fastDays, 10);
  const slowNum = Number.parseInt(slowDays, 10);
  const targetVolNum = Number.parseFloat(targetVolPct);
  const vtVolNum = Number.parseInt(vtVolLookback, 10);
  const maxLevNum = Number.parseFloat(maxLeverage);
  const amountNum = Number.parseFloat(amount);

  const isDriftValid = Number.isFinite(driftNum) && driftNum >= 0.1 && driftNum < 100;
  const isRiskParityValid = Number.isInteger(rpVolNum) && rpVolNum >= 5 && rpVolNum <= 504;
  const isFastDaysValid = Number.isInteger(fastNum) && fastNum > 0;
  const isSlowDaysValid = Number.isInteger(slowNum) && slowNum > 0 && slowNum <= 2520;
  const isTrendValid = isFastDaysValid && isSlowDaysValid && slowNum > fastNum;
  const isTargetVolValid = Number.isFinite(targetVolNum) && targetVolNum > 0 && targetVolNum <= 100;
  const isVtLookbackValid = Number.isInteger(vtVolNum) && vtVolNum >= 5 && vtVolNum <= 504;
  const isMaxLevValid = Number.isFinite(maxLevNum) && maxLevNum >= 0.1 && maxLevNum <= 5;
  const isDcaValid = Number.isFinite(amountNum) && amountNum > 0;

  const showDriftError = driftThresholdPct.trim().length > 0 && !isDriftValid;
  const showRiskParityError = rpVolLookback.trim().length > 0 && !isRiskParityValid;
  const showTrendError =
    (fastDays.trim().length > 0 && !isFastDaysValid) ||
    (slowDays.trim().length > 0 && !isSlowDaysValid) ||
    (fastDays.trim().length > 0 && slowDays.trim().length > 0 && !isTrendValid);
  const showVolTargetError =
    (targetVolPct.trim().length > 0 && !isTargetVolValid) ||
    (vtVolLookback.trim().length > 0 && !isVtLookbackValid) ||
    (maxLeverage.trim().length > 0 && !isMaxLevValid);
  const showDcaError = amount.trim().length > 0 && !isDcaValid;

  const buildStrategy = (usePlaceholderDefaults: boolean): Strategy | null => {
    const cleanCash = cashTicker.trim().toUpperCase();
    let draft: Strategy;
    if (category === 'rebalance') {
      if (rebalanceMode === 'drift_band') {
        const threshold =
          driftThresholdPct.trim().length > 0
            ? isDriftValid
              ? driftNum
              : null
            : usePlaceholderDefaults
              ? 3
              : null;
        if (threshold === null) return null;
        draft = {
          kind: 'drift_band_rebalance',
          name: '',
          threshold_pct: threshold,
        };
      } else {
        draft = {
          kind: 'time_based_rebalance',
          name: '',
          schedule: { mode: 'calendar', cadence },
        };
      }
    } else if (category === 'risk_parity') {
      const lookback =
        rpVolLookback.trim().length > 0
          ? isRiskParityValid
            ? rpVolNum
            : null
          : usePlaceholderDefaults
            ? 63
            : null;
      if (lookback === null) return null;
      draft = {
        kind: 'risk_parity',
        name: '',
        vol_lookback_days: lookback,
        check_frequency: rpFrequency,
      };
    } else if (category === 'trend_following') {
      const fast =
        fastDays.trim().length > 0
          ? isFastDaysValid
            ? fastNum
            : null
          : usePlaceholderDefaults
            ? 21
            : null;
      const slow =
        slowDays.trim().length > 0
          ? isSlowDaysValid
            ? slowNum
            : null
          : usePlaceholderDefaults
            ? 126
            : null;
      if (fast === null || slow === null || slow <= fast) return null;
      draft = {
        kind: 'trend_following',
        name: '',
        fast_lookback_days: fast,
        slow_lookback_days: slow,
        check_frequency: checkFrequency,
        cash_ticker: cleanCash.length > 0 ? cleanCash : null,
      };
    } else if (category === 'volatility_targeting') {
      const targetVol =
        targetVolPct.trim().length > 0
          ? isTargetVolValid
            ? targetVolNum
            : null
          : usePlaceholderDefaults
            ? 15
            : null;
      const lookback =
        vtVolLookback.trim().length > 0
          ? isVtLookbackValid
            ? vtVolNum
            : null
          : usePlaceholderDefaults
            ? 63
            : null;
      const maxLev =
        maxLeverage.trim().length > 0
          ? isMaxLevValid
            ? maxLevNum
            : null
          : usePlaceholderDefaults
            ? 2
            : null;
      if (targetVol === null || lookback === null || maxLev === null) return null;
      draft = {
        kind: 'volatility_targeting',
        name: '',
        target_vol_pct: targetVol,
        vol_lookback_days: lookback,
        max_leverage: maxLev,
        scale_by_breadth: scaleByBreadth,
        check_frequency: vtFrequency,
      };
    } else if (category === 'dividend_reinvestment') {
      draft = {
        kind: 'dividend_reinvestment',
        name: '',
        policy: dividendPolicy,
      };
    } else {
      const amt =
        amount.trim().length > 0
          ? isDcaValid
            ? amountNum
            : null
          : usePlaceholderDefaults
            ? 500
            : null;
      if (amt === null) return null;
      draft = {
        kind: 'dca',
        name: '',
        direction,
        amount: amt,
        frequency: dcaFrequency,
      };
    }
    return {
      ...draft,
      name: formatStrategyName(draft),
    };
  };

  const currentStrategy = buildStrategy(false);
  const previewStrategy = currentStrategy ?? buildStrategy(true);
  const currentKey = currentStrategy ? strategyKey(currentStrategy) : null;
  const previewKey = previewStrategy ? strategyKey(previewStrategy) : null;
  const deterministicName = currentStrategy ? currentStrategy.name : null;
  const previewName = previewStrategy ? previewStrategy.name : null;
  const isDuplicate =
    currentKey !== null && strategies.some((s) => strategyKey(s) === currentKey);
  const isPreviewDuplicate =
    !isDuplicate && previewKey !== null && strategies.some((s) => strategyKey(s) === previewKey);
  const canSave = currentStrategy !== null && !isDuplicate;
  const hasVisibleRangeError =
    (category === 'rebalance' && rebalanceMode === 'drift_band' && showDriftError) ||
    (category === 'risk_parity' && showRiskParityError) ||
    (category === 'trend_following' && showTrendError) ||
    (category === 'volatility_targeting' && showVolTargetError) ||
    (category === 'dca' && showDcaError);
  const saveDisabledReason = canSave
    ? null
    : isDuplicate
      ? `${deterministicName} is already saved — change parameters to create a new strategy.`
      : hasVisibleRangeError
        ? 'Fix the parameter validation error above before saving.'
        : isPreviewDuplicate
          ? `${previewName} is already saved — enter different parameters to create a new strategy.`
          : 'Enter strategy parameters above to save.';

  const resetForm = () => {
    setCategory('rebalance');
    setRebalanceMode('drift_band');
    setDriftThresholdPct('');
    setCadence('monthly');
    setRpVolLookback('');
    setRpFrequency('weekly');
    setFastDays('');
    setSlowDays('');
    setCheckFrequency('weekly');
    setCashTicker('');
    setTargetVolPct('');
    setVtVolLookback('');
    setMaxLeverage('');
    setScaleByBreadth(true);
    setVtFrequency('weekly');
    setDirection('contribute');
    setAmount('');
    setDcaFrequency('monthly');
    setDividendPolicy('water_fill');
  };

  const handleSave = () => {
    if (!canSave || !currentStrategy || !onSaveStrategy) return;
    onSaveStrategy(currentStrategy);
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
            Create reusable Rebalance, Risk Parity, Trend Following, Vol Targeting, or DCA
            strategies and attach them to any portfolio on the Backtest page.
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
            No saved strategies yet. Create Rebalance, Risk Parity, Trend Following, Vol Targeting,
            or DCA rules on the right, then attach them to any portfolio or sub-portfolio.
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
              volatility, or schedule cashflows.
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

        <div className="flex items-center justify-between gap-3 rounded-xl border border-slate-800/80 bg-slate-950/70 px-3 py-2">
          <span className="text-[11px] font-medium tracking-wider text-slate-500 uppercase">
            Name
          </span>
          {deterministicName ? (
            <span className="truncate font-mono text-xs font-semibold text-emerald-300">
              {deterministicName}
            </span>
          ) : previewName ? (
            <span className="truncate font-mono text-xs font-medium text-slate-400">
              {previewName}
            </span>
          ) : (
            <span className="truncate text-xs text-slate-500">Enter parameters…</span>
          )}
        </div>

        {category === 'rebalance' && (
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
        )}

        {category === 'risk_parity' && (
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
                  min="5"
                  max="2520"
                  placeholder="63"
                  value={rpVolLookback}
                  onChange={(e) => setRpVolLookback(e.target.value)}
                  className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                />
              </div>
              <div>
                <label
                  htmlFor="rp-check-freq"
                  className="block text-[11px] font-medium text-slate-400"
                >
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
              Dynamically weights holdings inversely to their trailing realized volatility (1/σ) so
              each asset contributes balanced risk. Composes cleanly before Trend Following.
            </p>
            {showRiskParityError && (
              <p className="text-xs text-amber-400">
                Volatility lookback must be between 5 and 2,520 trading days.
              </p>
            )}
          </div>
        )}

        {category === 'trend_following' && (
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label
                htmlFor="trend-fast-days"
                className="block text-[11px] font-medium text-slate-400"
              >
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
              <label
                htmlFor="trend-slow-days"
                className="block text-[11px] font-medium text-slate-400"
              >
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
              <input
                id="trend-cash-ticker"
                type="text"
                value={cashTicker}
                onChange={(e) => setCashTicker(e.target.value.toUpperCase())}
                placeholder="Blank = Cash (Risk-Free Rate)"
                className="mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 uppercase placeholder:font-sans placeholder:normal-case placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
              />
            </div>
            {showTrendError && (
              <p className="col-span-2 text-xs text-amber-400">
                Fast lookback must be positive and shorter than slow lookback.
              </p>
            )}
          </div>
        )}

        {category === 'volatility_targeting' && (
          <div className="space-y-3">
            <div className="grid grid-cols-2 gap-3">
              <div>
                <label
                  htmlFor="vt-target-vol"
                  className="block text-[11px] font-medium text-slate-400"
                >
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
                  max="2520"
                  placeholder="63"
                  value={vtVolLookback}
                  onChange={(e) => setVtVolLookback(e.target.value)}
                  className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                />
              </div>
              <div>
                <label
                  htmlFor="vt-max-leverage"
                  className="block text-[11px] font-medium text-slate-400"
                >
                  Max Leverage (x)
                </label>
                <input
                  id="vt-max-leverage"
                  type="number"
                  min="0.1"
                  max="5"
                  step="0.25"
                  placeholder="2"
                  value={maxLeverage}
                  onChange={(e) => setMaxLeverage(e.target.value)}
                  className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                />
              </div>
              <div>
                <label
                  htmlFor="vt-check-freq"
                  className="block text-[11px] font-medium text-slate-400"
                >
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
            <label className="flex cursor-pointer items-center gap-2 text-xs text-slate-300">
              <input
                type="checkbox"
                checked={scaleByBreadth}
                onChange={(e) => setScaleByBreadth(e.target.checked)}
                className="h-3.5 w-3.5 rounded border-slate-700 bg-slate-950 text-emerald-500 focus:ring-emerald-500"
              />
              <span>Scale target volatility by active trend breadth</span>
            </label>
            <p className="text-[11px] text-slate-500">
              Scales exposure using rolling covariance to hit target vol (borrowing at the risk-free
              rate above 100% up to max leverage). Attach after Risk Parity &amp; Trend Following
              for full Prometheus sizing.
            </p>
            {showVolTargetError && (
              <p className="text-xs text-amber-400">
                Target vol must be 0–100%, lookback 5–2,520 days, and max leverage 0.1x–5.0x.
              </p>
            )}
          </div>
        )}

        {category === 'dca' && (
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div>
              <label
                htmlFor="dca-direction"
                className="block text-[11px] font-medium text-slate-400"
              >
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
              <label
                htmlFor="dca-frequency"
                className="block text-[11px] font-medium text-slate-400"
              >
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
              <p className="text-xs text-amber-400 sm:col-span-3">
                Amount must be greater than $0.
              </p>
            )}
          </div>
        )}

        {category === 'dividend_reinvestment' && (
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
        )}

        {isDuplicate && (
          <p className="text-xs text-amber-400">
            {deterministicName} is already saved — change parameters to create a new strategy.
          </p>
        )}

        <DisabledTooltip reason={saveDisabledReason} block>
          <button
            type="button"
            onClick={handleSave}
            disabled={!canSave}
            title={saveDisabledReason ?? undefined}
            className="inline-flex w-full items-center justify-center gap-1.5 rounded-xl bg-emerald-500 px-4 py-2.5 text-xs font-semibold text-slate-950 transition hover:bg-emerald-400 disabled:cursor-not-allowed disabled:bg-slate-800 disabled:text-slate-500"
          >
            {isDuplicate ? (
              <>
                <Check className="h-3.5 w-3.5" />
                Already Saved
              </>
            ) : (
              <>
                <Plus className="h-3.5 w-3.5" />
                Save Strategy
              </>
            )}
          </button>
        </DisabledTooltip>
      </div>
      </div>
    </div>
  );
}
