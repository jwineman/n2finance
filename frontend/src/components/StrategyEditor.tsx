import { Check, ChevronDown, Plus, X } from 'lucide-react';
import { useState } from 'react';
import type { Portfolio } from '../lib/portfolioStore';
import {
  DEFAULT_BORROW_SPREAD_PCT,
  formatStrategyName,
  formatStrategySummary,
  portfoliosUsingStrategy,
  strategyKey,
} from '../lib/strategyStore';
import {
  DEFAULT_DIVIDEND_TAX_PCT,
  DEFAULT_LONG_TERM_TAX_PCT,
  DEFAULT_SHORT_TERM_TAX_PCT,
} from '../lib/taxEstimate';
import type {
  BorrowRate,
  CashFlowDirection,
  DcaFrequency,
  DividendPolicy,
  LeverageCheckFreq,
  LotMethod,
  RebalanceCadence,
  Strategy,
  TrendRebalanceFreq,
  VolTargetMode,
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
  | 'leverage'
  | 'dca'
  | 'dividend_reinvestment'
  | 'tax_drag';
type RebalanceMode = 'drift_band' | 'time_based';
type LeverageUiMode = 'fixed_ratio' | 'fixed_debt' | 'max_leverage';
type BorrowRateMode = 'risk_free_plus_spread' | 'fixed';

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

  // Volatility Targeting fields (unlevered <= 1x; pair with Leverage Max Leverage for margin)
  const [targetVolPct, setTargetVolPct] = useState('');
  const [vtVolLookback, setVtVolLookback] = useState('');
  const [vtTargetMode, setVtTargetMode] = useState<VolTargetMode>('breadth_scaled');
  const [vtFrequency, setVtFrequency] = useState<TrendRebalanceFreq>('weekly');

  // Leverage fields
  const [leverageMode, setLeverageMode] = useState<LeverageUiMode>('fixed_ratio');
  const [targetLeverageRatio, setTargetLeverageRatio] = useState('');
  const [fixedDebtAmount, setFixedDebtAmount] = useState('');
  const [maxLeverageCap, setMaxLeverageCap] = useState('');
  const [leverageFrequency, setLeverageFrequency] = useState<LeverageCheckFreq>('monthly');
  const [borrowRateMode, setBorrowRateMode] = useState<BorrowRateMode>('risk_free_plus_spread');
  const [borrowSpreadPct, setBorrowSpreadPct] = useState(String(DEFAULT_BORROW_SPREAD_PCT));
  const [fixedBorrowRatePct, setFixedBorrowRatePct] = useState('');

  // DCA fields
  const [direction, setDirection] = useState<CashFlowDirection>('contribute');
  const [amount, setAmount] = useState('');
  const [dcaFrequency, setDcaFrequency] = useState<DcaFrequency>('monthly');

  // Dividend handling fields
  const [dividendPolicy, setDividendPolicy] = useState<DividendPolicy>('water_fill');

  // Annual Tax Drag fields
  const [taxLotMethod, setTaxLotMethod] = useState<LotMethod>('fifo');
  const [taxStRatePct, setTaxStRatePct] = useState(String(DEFAULT_SHORT_TERM_TAX_PCT));
  const [taxLtRatePct, setTaxLtRatePct] = useState(String(DEFAULT_LONG_TERM_TAX_PCT));
  const [taxDivRatePct, setTaxDivRatePct] = useState(String(DEFAULT_DIVIDEND_TAX_PCT));

  const driftNum = Number.parseFloat(driftThresholdPct);
  const rpVolNum = Number.parseInt(rpVolLookback, 10);
  const fastNum = Number.parseInt(fastDays, 10);
  const slowNum = Number.parseInt(slowDays, 10);
  const targetVolNum = Number.parseFloat(targetVolPct);
  const vtVolNum = Number.parseInt(vtVolLookback, 10);
  const targetLevNum = Number.parseFloat(targetLeverageRatio);
  const debtAmtNum = Number.parseFloat(fixedDebtAmount);
  const maxLevCapNum = Number.parseFloat(maxLeverageCap);
  const borrowSpreadNum = Number.parseFloat(borrowSpreadPct);
  const fixedBorrowNum = Number.parseFloat(fixedBorrowRatePct);
  const amountNum = Number.parseFloat(amount);
  const taxStNum = Number.parseFloat(taxStRatePct);
  const taxLtNum = Number.parseFloat(taxLtRatePct);
  const taxDivNum = Number.parseFloat(taxDivRatePct);

  const isDriftValid = Number.isFinite(driftNum) && driftNum >= 0.1 && driftNum < 100;
  const isRiskParityValid = Number.isInteger(rpVolNum) && rpVolNum >= 5 && rpVolNum <= 504;
  const isFastDaysValid = Number.isInteger(fastNum) && fastNum > 0;
  const isSlowDaysValid = Number.isInteger(slowNum) && slowNum > 0 && slowNum <= 2520;
  const isTrendValid = isFastDaysValid && isSlowDaysValid && slowNum > fastNum;
  const isTargetVolValid = Number.isFinite(targetVolNum) && targetVolNum > 0 && targetVolNum <= 100;
  const isVtLookbackValid = Number.isInteger(vtVolNum) && vtVolNum >= 5 && vtVolNum <= 504;
  const isTargetLevValid = Number.isFinite(targetLevNum) && targetLevNum >= 1 && targetLevNum <= 5;
  const isDebtAmtValid = Number.isFinite(debtAmtNum) && debtAmtNum > 0 && debtAmtNum <= 1e9;
  const isMaxLevCapValid = Number.isFinite(maxLevCapNum) && maxLevCapNum >= 1 && maxLevCapNum <= 5;
  const isBorrowSpreadValid =
    Number.isFinite(borrowSpreadNum) && borrowSpreadNum >= 0 && borrowSpreadNum <= 50;
  const isFixedBorrowValid =
    Number.isFinite(fixedBorrowNum) && fixedBorrowNum >= 0 && fixedBorrowNum <= 50;
  const isDcaValid = Number.isFinite(amountNum) && amountNum > 0;
  const isTaxStValid = Number.isFinite(taxStNum) && taxStNum >= 0 && taxStNum <= 100;
  const isTaxLtValid = Number.isFinite(taxLtNum) && taxLtNum >= 0 && taxLtNum <= 100;
  const isTaxDivValid = Number.isFinite(taxDivNum) && taxDivNum >= 0 && taxDivNum <= 100;

  const showDriftError = driftThresholdPct.trim().length > 0 && !isDriftValid;
  const showRiskParityError = rpVolLookback.trim().length > 0 && !isRiskParityValid;
  const showTrendError =
    (fastDays.trim().length > 0 && !isFastDaysValid) ||
    (slowDays.trim().length > 0 && !isSlowDaysValid) ||
    (fastDays.trim().length > 0 && slowDays.trim().length > 0 && !isTrendValid);
  const showVolTargetError =
    (targetVolPct.trim().length > 0 && !isTargetVolValid) ||
    (vtVolLookback.trim().length > 0 && !isVtLookbackValid);
  const showLeverageError =
    (leverageMode === 'fixed_ratio' &&
      targetLeverageRatio.trim().length > 0 &&
      !isTargetLevValid) ||
    (leverageMode === 'fixed_debt' && fixedDebtAmount.trim().length > 0 && !isDebtAmtValid) ||
    (leverageMode === 'max_leverage' &&
      maxLeverageCap.trim().length > 0 &&
      !isMaxLevCapValid) ||
    (borrowRateMode === 'risk_free_plus_spread' &&
      borrowSpreadPct.trim().length > 0 &&
      !isBorrowSpreadValid) ||
    (borrowRateMode === 'fixed' && fixedBorrowRatePct.trim().length > 0 && !isFixedBorrowValid);
  const showDcaError = amount.trim().length > 0 && !isDcaValid;
  const showTaxDragError =
    (taxStRatePct.trim().length > 0 && !isTaxStValid) ||
    (taxLtRatePct.trim().length > 0 && !isTaxLtValid) ||
    (taxDivRatePct.trim().length > 0 && !isTaxDivValid);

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
      if (targetVol === null || lookback === null) return null;
      draft = {
        kind: 'volatility_targeting',
        name: '',
        target_vol_pct: targetVol,
        vol_lookback_days: lookback,
        target_mode: vtTargetMode,
        check_frequency: vtFrequency,
      };
    } else if (category === 'leverage') {
      let borrowRate: BorrowRate | null;
      if (borrowRateMode === 'risk_free_plus_spread') {
        const spread =
          borrowSpreadPct.trim().length > 0
            ? isBorrowSpreadValid
              ? borrowSpreadNum
              : null
            : usePlaceholderDefaults
              ? DEFAULT_BORROW_SPREAD_PCT
              : null;
        borrowRate =
          spread !== null ? { kind: 'risk_free_plus_spread', spread_pct: spread } : null;
      } else {
        const fixedRate =
          fixedBorrowRatePct.trim().length > 0
            ? isFixedBorrowValid
              ? fixedBorrowNum
              : null
            : usePlaceholderDefaults
              ? 6.5
              : null;
        borrowRate = fixedRate !== null ? { kind: 'fixed', rate_pct: fixedRate } : null;
      }
      if (!borrowRate) return null;

      if (leverageMode === 'fixed_ratio') {
        const ratio =
          targetLeverageRatio.trim().length > 0
            ? isTargetLevValid
              ? targetLevNum
              : null
            : usePlaceholderDefaults
              ? 1.5
              : null;
        if (ratio === null) return null;
        draft = {
          kind: 'leverage',
          name: '',
          mode: {
            mode: 'fixed_ratio',
            target_leverage: ratio,
            check_frequency: leverageFrequency,
          },
          borrow_rate: borrowRate,
        };
      } else if (leverageMode === 'fixed_debt') {
        const debt =
          fixedDebtAmount.trim().length > 0
            ? isDebtAmtValid
              ? debtAmtNum
              : null
            : usePlaceholderDefaults
              ? 5000
              : null;
        if (debt === null) return null;
        draft = {
          kind: 'leverage',
          name: '',
          mode: {
            mode: 'fixed_debt',
            debt_amount: debt,
            check_frequency: leverageFrequency,
          },
          borrow_rate: borrowRate,
        };
      } else {
        const cap =
          maxLeverageCap.trim().length > 0
            ? isMaxLevCapValid
              ? maxLevCapNum
              : null
            : usePlaceholderDefaults
              ? 2
              : null;
        if (cap === null) return null;
        draft = {
          kind: 'leverage',
          name: '',
          mode: {
            mode: 'max_leverage',
            max_leverage: cap,
          },
          borrow_rate: borrowRate,
        };
      }
    } else if (category === 'dividend_reinvestment') {
      draft = {
        kind: 'dividend_reinvestment',
        name: '',
        policy: dividendPolicy,
      };
    } else if (category === 'tax_drag') {
      const st =
        taxStRatePct.trim().length > 0
          ? isTaxStValid
            ? taxStNum
            : null
          : usePlaceholderDefaults
            ? DEFAULT_SHORT_TERM_TAX_PCT
            : null;
      const lt =
        taxLtRatePct.trim().length > 0
          ? isTaxLtValid
            ? taxLtNum
            : null
          : usePlaceholderDefaults
            ? DEFAULT_LONG_TERM_TAX_PCT
            : null;
      const div =
        taxDivRatePct.trim().length > 0
          ? isTaxDivValid
            ? taxDivNum
            : null
          : usePlaceholderDefaults
            ? DEFAULT_DIVIDEND_TAX_PCT
            : null;
      if (st === null || lt === null || div === null) return null;
      draft = {
        kind: 'tax_drag',
        name: '',
        lot_method: taxLotMethod,
        short_term_rate_pct: st,
        long_term_rate_pct: lt,
        dividend_rate_pct: div,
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
    (category === 'leverage' && showLeverageError) ||
    (category === 'dca' && showDcaError) ||
    (category === 'tax_drag' && showTaxDragError);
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
    setVtTargetMode('breadth_scaled');
    setVtFrequency('weekly');
    setLeverageMode('fixed_ratio');
    setTargetLeverageRatio('');
    setFixedDebtAmount('');
    setMaxLeverageCap('');
    setLeverageFrequency('monthly');
    setBorrowRateMode('risk_free_plus_spread');
    setBorrowSpreadPct(String(DEFAULT_BORROW_SPREAD_PCT));
    setFixedBorrowRatePct('');
    setDirection('contribute');
    setAmount('');
    setDcaFrequency('monthly');
    setDividendPolicy('water_fill');
    setTaxLotMethod('fifo');
    setTaxStRatePct(String(DEFAULT_SHORT_TERM_TAX_PCT));
    setTaxLtRatePct(String(DEFAULT_LONG_TERM_TAX_PCT));
    setTaxDivRatePct(String(DEFAULT_DIVIDEND_TAX_PCT));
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
            Create reusable Rebalance, Risk Parity, Trend Following, Vol Targeting, Leverage,
            Dividends, or DCA strategies and attach them to any portfolio on the Backtest page.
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
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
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
                  max="504"
                  placeholder="63"
                  value={vtVolLookback}
                  onChange={(e) => setVtVolLookback(e.target.value)}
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
        )}

        {category === 'leverage' && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-slate-400">Leverage Mode</span>
              <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
                <button
                  type="button"
                  onClick={() => setLeverageMode('fixed_ratio')}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    leverageMode === 'fixed_ratio'
                      ? 'bg-slate-800 text-slate-100'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  Fixed Ratio
                </button>
                <button
                  type="button"
                  onClick={() => setLeverageMode('fixed_debt')}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    leverageMode === 'fixed_debt'
                      ? 'bg-slate-800 text-slate-100'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  Fixed Debt
                </button>
                <button
                  type="button"
                  onClick={() => setLeverageMode('max_leverage')}
                  className={`rounded-md px-2.5 py-1 font-medium transition ${
                    leverageMode === 'max_leverage'
                      ? 'bg-slate-800 text-slate-100'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  Max Leverage
                </button>
              </div>
            </div>

            {leverageMode === 'fixed_ratio' && (
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label
                    htmlFor="lev-target-ratio"
                    className="block text-[11px] font-medium text-slate-400"
                  >
                    Target Leverage (x)
                  </label>
                  <input
                    id="lev-target-ratio"
                    type="number"
                    min="1"
                    max="5"
                    step="0.25"
                    placeholder="1.5"
                    value={targetLeverageRatio}
                    onChange={(e) => setTargetLeverageRatio(e.target.value)}
                    className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                  />
                </div>
                <div>
                  <label
                    htmlFor="lev-check-freq"
                    className="block text-[11px] font-medium text-slate-400"
                  >
                    Check Cadence
                  </label>
                  <div className="relative mt-1">
                    <select
                      id="lev-check-freq"
                      value={leverageFrequency}
                      onChange={(e) => setLeverageFrequency(e.target.value as LeverageCheckFreq)}
                      className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                    >
                      <option value="daily">Daily</option>
                      <option value="weekly">Weekly</option>
                      <option value="monthly">Monthly</option>
                      <option value="quarterly">Quarterly</option>
                    </select>
                    <ChevronDown
                      className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                      aria-hidden="true"
                    />
                  </div>
                </div>
              </div>
            )}

            {leverageMode === 'fixed_debt' && (
              <div className="grid grid-cols-2 gap-3">
                <div>
                  <label
                    htmlFor="lev-debt-amount"
                    className="block text-[11px] font-medium text-slate-400"
                  >
                    Debt Amount ($)
                  </label>
                  <input
                    id="lev-debt-amount"
                    type="number"
                    min="1"
                    step="500"
                    placeholder="5000"
                    value={fixedDebtAmount}
                    onChange={(e) => setFixedDebtAmount(e.target.value)}
                    className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                  />
                </div>
                <div>
                  <label
                    htmlFor="lev-debt-check-freq"
                    className="block text-[11px] font-medium text-slate-400"
                  >
                    Check Cadence
                  </label>
                  <div className="relative mt-1">
                    <select
                      id="lev-debt-check-freq"
                      value={leverageFrequency}
                      onChange={(e) => setLeverageFrequency(e.target.value as LeverageCheckFreq)}
                      className="w-full appearance-none rounded-lg border border-slate-700/80 bg-slate-950 py-1.5 pr-8 pl-2.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                    >
                      <option value="daily">Daily</option>
                      <option value="weekly">Weekly</option>
                      <option value="monthly">Monthly</option>
                      <option value="quarterly">Quarterly</option>
                    </select>
                    <ChevronDown
                      className="pointer-events-none absolute top-1/2 right-2.5 h-3.5 w-3.5 -translate-y-1/2 text-slate-400"
                      aria-hidden="true"
                    />
                  </div>
                </div>
              </div>
            )}

            {leverageMode === 'max_leverage' && (
              <div className="max-w-[180px]">
                <label
                  htmlFor="lev-max-cap"
                  className="block text-[11px] font-medium text-slate-400"
                >
                  Max Leverage (x)
                </label>
                <input
                  id="lev-max-cap"
                  type="number"
                  min="1"
                  max="5"
                  step="0.25"
                  placeholder="2"
                  value={maxLeverageCap}
                  onChange={(e) => setMaxLeverageCap(e.target.value)}
                  className="tabular-nums mt-1 w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                />
              </div>
            )}

            <div className="space-y-2 rounded-lg border border-slate-800/80 bg-slate-950/60 p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-slate-400">Borrow Rate</span>
                <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => setBorrowRateMode('risk_free_plus_spread')}
                    className={`rounded-md px-2 py-0.5 font-medium transition ${
                      borrowRateMode === 'risk_free_plus_spread'
                        ? 'bg-slate-800 text-slate-100'
                        : 'text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    ^IRX + Spread
                  </button>
                  <button
                    type="button"
                    onClick={() => setBorrowRateMode('fixed')}
                    className={`rounded-md px-2 py-0.5 font-medium transition ${
                      borrowRateMode === 'fixed'
                        ? 'bg-slate-800 text-slate-100'
                        : 'text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    Fixed %
                  </button>
                </div>
              </div>

              {borrowRateMode === 'risk_free_plus_spread' ? (
                <div className="flex items-center gap-2">
                  <label
                    htmlFor="lev-borrow-spread"
                    className="text-[11px] font-medium text-slate-400"
                  >
                    Spread above ^IRX (%)
                  </label>
                  <div className="relative w-24">
                    <input
                      id="lev-borrow-spread"
                      type="number"
                      min="0"
                      max="50"
                      step="0.25"
                      placeholder="1.5"
                      value={borrowSpreadPct}
                      onChange={(e) => setBorrowSpreadPct(e.target.value)}
                      className="tabular-nums w-full rounded-lg border border-slate-700/80 bg-slate-950 py-1 pr-6 pl-2 text-right font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                    />
                    <span className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-[11px] text-slate-500">
                      %
                    </span>
                  </div>
                </div>
              ) : (
                <div className="flex items-center gap-2">
                  <label
                    htmlFor="lev-borrow-fixed"
                    className="text-[11px] font-medium text-slate-400"
                  >
                    Annual Borrow Rate (%)
                  </label>
                  <div className="relative w-24">
                    <input
                      id="lev-borrow-fixed"
                      type="number"
                      min="0"
                      max="50"
                      step="0.25"
                      placeholder="6.5"
                      value={fixedBorrowRatePct}
                      onChange={(e) => setFixedBorrowRatePct(e.target.value)}
                      className="tabular-nums w-full rounded-lg border border-slate-700/80 bg-slate-950 py-1 pr-6 pl-2 text-right font-mono text-xs text-slate-100 placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
                    />
                    <span className="pointer-events-none absolute top-1/2 right-2 -translate-y-1/2 text-[11px] text-slate-500">
                      %
                    </span>
                  </div>
                </div>
              )}
            </div>

            <p className="text-[11px] leading-relaxed text-slate-500">
              {leverageMode === 'fixed_ratio'
                ? 'Maintains a constant gross leverage multiplier (e.g. 1.5x = 150% invested, -50% margin cash), re-levered on the selected cadence. Liquidates to $0 if net equity hits $0.'
                : leverageMode === 'fixed_debt'
                  ? 'Borrows a fixed dollar amount at inception and pays accrued interest on each check so debt stays pinned at -$D (naturally deleveraging as equity grows).'
                  : 'Allows dynamic scalers like Volatility Targeting to borrow on margin up to Max Leverage without forcing leverage on its own.'}
            </p>
            {showLeverageError && (
              <p className="text-xs text-amber-400">
                {leverageMode === 'fixed_debt'
                  ? 'Debt amount must be greater than $0 and borrow rate between 0% and 50%.'
                  : 'Leverage must be between 1.0x and 5.0x and borrow rate between 0% and 50%.'}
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

        {category === 'tax_drag' && (
          <div className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-slate-400">Lot Method</span>
              <div className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-xs">
                <button
                  type="button"
                  onClick={() => setTaxLotMethod('fifo')}
                  className={`rounded-md px-2.5 py-1 font-mono font-medium transition ${
                    taxLotMethod === 'fifo'
                      ? 'bg-slate-800 text-slate-100'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  FIFO
                </button>
                <button
                  type="button"
                  onClick={() => setTaxLotMethod('hifo')}
                  className={`rounded-md px-2.5 py-1 font-mono font-medium transition ${
                    taxLotMethod === 'hifo'
                      ? 'bg-slate-800 text-slate-100'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  HIFO
                </button>
              </div>
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              <div>
                <label
                  htmlFor="strategy-tax-st"
                  className="mb-1 block text-[11px] font-medium text-slate-400"
                >
                  Short-Term Tax Rate (%)
                </label>
                <input
                  id="strategy-tax-st"
                  type="number"
                  min={0}
                  max={100}
                  step={0.5}
                  placeholder={String(DEFAULT_SHORT_TERM_TAX_PCT)}
                  value={taxStRatePct}
                  onChange={(e) => setTaxStRatePct(e.target.value)}
                  className="w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                />
              </div>
              <div>
                <label
                  htmlFor="strategy-tax-lt"
                  className="mb-1 block text-[11px] font-medium text-slate-400"
                >
                  Long-Term Tax Rate (%)
                </label>
                <input
                  id="strategy-tax-lt"
                  type="number"
                  min={0}
                  max={100}
                  step={0.5}
                  placeholder={String(DEFAULT_LONG_TERM_TAX_PCT)}
                  value={taxLtRatePct}
                  onChange={(e) => setTaxLtRatePct(e.target.value)}
                  className="w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                />
              </div>
              <div>
                <label
                  htmlFor="strategy-tax-div"
                  className="mb-1 block text-[11px] font-medium text-slate-400"
                >
                  Dividend Tax Rate (%)
                </label>
                <input
                  id="strategy-tax-div"
                  type="number"
                  min={0}
                  max={100}
                  step={0.5}
                  placeholder={String(DEFAULT_DIVIDEND_TAX_PCT)}
                  value={taxDivRatePct}
                  onChange={(e) => setTaxDivRatePct(e.target.value)}
                  className="w-full rounded-lg border border-slate-700/80 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                />
              </div>
            </div>
            {showTaxDragError && (
              <p className="text-xs text-amber-400">
                Tax rates must be between 0% and 100%.
              </p>
            )}
            <p className="text-[11px] leading-relaxed text-slate-400">
              Deducts prior calendar year realized capital gains (with IRS-style ST/LT loss
              carryforwards) and cash dividend taxes on the first trading day on or after April 15,
              spending cash first and selling holdings pro-rata if needed. Excludes wash-sale rules
              and per-ETF K-1 / Section 1256 tax character.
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
