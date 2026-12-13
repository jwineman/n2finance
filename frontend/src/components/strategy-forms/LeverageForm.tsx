import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import { DEFAULT_BORROW_SPREAD_PCT } from '../../lib/strategyStore';
import type { BorrowRate, LeverageCheckFreq, Strategy } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

type LeverageUiMode = 'fixed_ratio' | 'fixed_debt' | 'max_leverage';
type BorrowRateMode = 'risk_free_plus_spread' | 'fixed';

export function LeverageForm({ strategies, onSave }: StrategySubFormProps) {
  const [leverageMode, setLeverageMode] = useState<LeverageUiMode>('fixed_ratio');
  const [targetLeverageRatio, setTargetLeverageRatio] = useState('');
  const [fixedDebtAmount, setFixedDebtAmount] = useState('');
  const [maxLeverageCap, setMaxLeverageCap] = useState('');
  const [leverageFrequency, setLeverageFrequency] = useState<LeverageCheckFreq>('monthly');
  const [borrowRateMode, setBorrowRateMode] = useState<BorrowRateMode>('risk_free_plus_spread');
  const [borrowSpreadPct, setBorrowSpreadPct] = useState(String(DEFAULT_BORROW_SPREAD_PCT));
  const [fixedBorrowRatePct, setFixedBorrowRatePct] = useState('');

  const targetLevNum = Number.parseFloat(targetLeverageRatio);
  const debtAmtNum = Number.parseFloat(fixedDebtAmount);
  const maxLevCapNum = Number.parseFloat(maxLeverageCap);
  const borrowSpreadNum = Number.parseFloat(borrowSpreadPct);
  const fixedBorrowNum = Number.parseFloat(fixedBorrowRatePct);

  const isTargetLevValid = Number.isFinite(targetLevNum) && targetLevNum >= 1 && targetLevNum <= 5;
  const isDebtAmtValid = Number.isFinite(debtAmtNum) && debtAmtNum > 0 && debtAmtNum <= 1e9;
  const isMaxLevCapValid = Number.isFinite(maxLevCapNum) && maxLevCapNum >= 1 && maxLevCapNum <= 5;
  const isBorrowSpreadValid =
    Number.isFinite(borrowSpreadNum) && borrowSpreadNum >= 0 && borrowSpreadNum <= 50;
  const isFixedBorrowValid =
    Number.isFinite(fixedBorrowNum) && fixedBorrowNum >= 0 && fixedBorrowNum <= 50;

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

  const build = (useDefaults: boolean): Strategy | null => {
    let borrowRate: BorrowRate | null;
    if (borrowRateMode === 'risk_free_plus_spread') {
      const spread = resolveNumericField(
        borrowSpreadPct,
        borrowSpreadNum,
        isBorrowSpreadValid,
        DEFAULT_BORROW_SPREAD_PCT,
        useDefaults
      );
      borrowRate = spread !== null ? { kind: 'risk_free_plus_spread', spread_pct: spread } : null;
    } else {
      const fixedRate = resolveNumericField(
        fixedBorrowRatePct,
        fixedBorrowNum,
        isFixedBorrowValid,
        6.5,
        useDefaults
      );
      borrowRate = fixedRate !== null ? { kind: 'fixed', rate_pct: fixedRate } : null;
    }
    if (!borrowRate) return null;

    if (leverageMode === 'fixed_ratio') {
      const ratio = resolveNumericField(
        targetLeverageRatio,
        targetLevNum,
        isTargetLevValid,
        1.5,
        useDefaults
      );
      if (ratio === null) return null;
      return withCanonicalName({
        kind: 'leverage',
        name: '',
        mode: {
          mode: 'fixed_ratio',
          target_leverage: ratio,
          check_frequency: leverageFrequency,
        },
        borrow_rate: borrowRate,
      });
    }
    if (leverageMode === 'fixed_debt') {
      const debt = resolveNumericField(
        fixedDebtAmount,
        debtAmtNum,
        isDebtAmtValid,
        5000,
        useDefaults
      );
      if (debt === null) return null;
      return withCanonicalName({
        kind: 'leverage',
        name: '',
        mode: {
          mode: 'fixed_debt',
          debt_amount: debt,
          check_frequency: leverageFrequency,
        },
        borrow_rate: borrowRate,
      });
    }
    const cap = resolveNumericField(
      maxLeverageCap,
      maxLevCapNum,
      isMaxLevCapValid,
      2,
      useDefaults
    );
    if (cap === null) return null;
    return withCanonicalName({
      kind: 'leverage',
      name: '',
      mode: {
        mode: 'max_leverage',
        max_leverage: cap,
      },
      borrow_rate: borrowRate,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showLeverageError}
      onSave={onSave}
    >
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
            <label htmlFor="lev-max-cap" className="block text-[11px] font-medium text-slate-400">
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
    </StrategyFormFrame>
  );
}
