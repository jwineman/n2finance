import { useState } from 'react';
import {
  DEFAULT_DIVIDEND_TAX_PCT,
  DEFAULT_LONG_TERM_TAX_PCT,
  DEFAULT_SHORT_TERM_TAX_PCT,
} from '../../lib/taxEstimate';
import type { LotMethod, Strategy } from '../../types';
import {
  resolveNumericField,
  StrategyFormFrame,
  withCanonicalName,
  type StrategySubFormProps,
} from './StrategyFormFrame';

export function TaxDragForm({ strategies, onSave }: StrategySubFormProps) {
  const [taxLotMethod, setTaxLotMethod] = useState<LotMethod>('fifo');
  const [taxStRatePct, setTaxStRatePct] = useState(String(DEFAULT_SHORT_TERM_TAX_PCT));
  const [taxLtRatePct, setTaxLtRatePct] = useState(String(DEFAULT_LONG_TERM_TAX_PCT));
  const [taxDivRatePct, setTaxDivRatePct] = useState(String(DEFAULT_DIVIDEND_TAX_PCT));

  const taxStNum = Number.parseFloat(taxStRatePct);
  const taxLtNum = Number.parseFloat(taxLtRatePct);
  const taxDivNum = Number.parseFloat(taxDivRatePct);

  const isTaxStValid = Number.isFinite(taxStNum) && taxStNum >= 0 && taxStNum <= 100;
  const isTaxLtValid = Number.isFinite(taxLtNum) && taxLtNum >= 0 && taxLtNum <= 100;
  const isTaxDivValid = Number.isFinite(taxDivNum) && taxDivNum >= 0 && taxDivNum <= 100;
  const showTaxDragError =
    (taxStRatePct.trim().length > 0 && !isTaxStValid) ||
    (taxLtRatePct.trim().length > 0 && !isTaxLtValid) ||
    (taxDivRatePct.trim().length > 0 && !isTaxDivValid);

  const build = (useDefaults: boolean): Strategy | null => {
    const st = resolveNumericField(
      taxStRatePct,
      taxStNum,
      isTaxStValid,
      DEFAULT_SHORT_TERM_TAX_PCT,
      useDefaults
    );
    const lt = resolveNumericField(
      taxLtRatePct,
      taxLtNum,
      isTaxLtValid,
      DEFAULT_LONG_TERM_TAX_PCT,
      useDefaults
    );
    const div = resolveNumericField(
      taxDivRatePct,
      taxDivNum,
      isTaxDivValid,
      DEFAULT_DIVIDEND_TAX_PCT,
      useDefaults
    );
    if (st === null || lt === null || div === null) return null;
    return withCanonicalName({
      kind: 'tax_drag',
      name: '',
      lot_method: taxLotMethod,
      short_term_rate_pct: st,
      long_term_rate_pct: lt,
      dividend_rate_pct: div,
    });
  };

  return (
    <StrategyFormFrame
      strategies={strategies}
      currentStrategy={build(false)}
      previewStrategy={build(true)}
      hasValidationError={showTaxDragError}
      onSave={onSave}
    >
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
          <p className="text-xs text-amber-400">Tax rates must be between 0% and 100%.</p>
        )}
        <p className="text-[11px] leading-relaxed text-slate-400">
          Deducts prior calendar year realized capital gains (with IRS-style ST/LT loss
          carryforwards) and cash dividend taxes on the first trading day on or after April 15,
          spending cash first and selling holdings pro-rata if needed. Excludes wash-sale rules and
          per-ETF K-1 / Section 1256 tax character.
        </p>
      </div>
    </StrategyFormFrame>
  );
}
