import { Receipt } from 'lucide-react';
import { useMemo, useState } from 'react';
import {
  DEFAULT_TAX_INPUTS,
  parseTaxSettings,
  summarizePortfolioTaxes,
  type TaxEstimateInputs,
  type TaxSettings,
} from '../lib/taxEstimate';
import type { PortfolioResult } from '../types';
import { formatCurrency, formatSignedCurrency } from '../utils';

export { DEFAULT_TAX_INPUTS, parseTaxSettings, type TaxEstimateInputs, type TaxSettings };

interface TaxEstimateCardProps {
  portfolio: PortfolioResult;
  /** Elapsed years in the active chart window, used to annualize total tax estimates. */
  years?: number;
  inputs?: TaxEstimateInputs;
  onChangeInputs?: (next: TaxEstimateInputs) => void;
}

function formatAnnualizedTaxSuffix(totalTax: number, years: number | undefined): string | null {
  if (years === undefined || !Number.isFinite(years) || years <= 0) return null;
  return `${formatCurrency(totalTax / years, 0)}/yr`;
}

export function TaxEstimateCard({
  portfolio,
  years,
  inputs,
  onChangeInputs,
}: TaxEstimateCardProps) {
  const [localInputs, setLocalInputs] = useState<TaxEstimateInputs>(DEFAULT_TAX_INPUTS);

  const activeInputs = inputs ?? localInputs;
  const updateInputs = (patch: Partial<TaxEstimateInputs>) => {
    const next: TaxEstimateInputs = { ...activeInputs, ...patch };
    if (onChangeInputs) {
      onChangeInputs(next);
    } else {
      setLocalInputs(next);
    }
  };

  const { lotMethod, shortTermRatePct, longTermRatePct } = useMemo(
    () => parseTaxSettings(activeInputs),
    [activeInputs]
  );

  const events = portfolio.rebalance_events;
  const taxDrag = portfolio.tax_drag_summary;
  const hasTaxData = useMemo(
    () =>
      (portfolio.realized_gains?.length ?? 0) > 0 ||
      events.some((ev) => ev.realized_gains !== undefined),
    [portfolio.realized_gains, events]
  );

  const taxSummary = useMemo(
    () =>
      summarizePortfolioTaxes(
        portfolio.realized_gains,
        events,
        lotMethod,
        shortTermRatePct,
        longTermRatePct
      ),
    [portfolio.realized_gains, events, lotMethod, shortTermRatePct, longTermRatePct]
  );

  const annualizedEstTax = formatAnnualizedTaxSuffix(taxSummary.estimatedTax, years);
  const annualizedPaidTax = taxDrag
    ? formatAnnualizedTaxSuffix(taxDrag.total_tax_paid, years)
    : null;

  return (
    <section
      aria-label="Tax Estimate"
      className="overflow-hidden rounded-2xl border border-slate-800/90 bg-slate-900/75 shadow-xl shadow-black/30"
    >
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-800/80 px-5 py-4">
        <div className="flex items-center gap-2">
          <Receipt className="h-4 w-4 text-amber-400" />
          <div>
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
                Tax Estimate
              </h3>
              <span className="rounded-md border border-slate-700/80 bg-slate-950/80 px-2 py-0.5 font-mono text-[11px] font-medium text-emerald-300">
                {portfolio.label}
              </span>
            </div>
            <p className="mt-0.5 text-xs text-slate-400">
              Estimated capital gains tax on rebalance &amp; withdrawal sells over the selected
              timeframe
            </p>
          </div>
        </div>
        {taxDrag ? (
          <span
            title="Annual taxes actually deducted from portfolio cash/holdings on April 15"
            className="inline-flex items-center gap-1 rounded-full border border-emerald-500/35 bg-emerald-500/10 px-2.5 py-1 font-mono text-xs text-emerald-200"
          >
            <Receipt className="h-3 w-3 text-emerald-400" />
            Paid: {formatCurrency(taxDrag.total_tax_paid, 0)}
            {annualizedPaidTax ? ` (${annualizedPaidTax})` : ''}
          </span>
        ) : (
          hasTaxData && (
            <span
              title={`Estimated ${lotMethod.toUpperCase()} capital gains tax (${shortTermRatePct}% ST / ${longTermRatePct}% LT) over selected timeframe`}
              className="inline-flex items-center gap-1 rounded-full border border-amber-500/35 bg-amber-500/10 px-2.5 py-1 font-mono text-xs text-amber-200"
            >
              <Receipt className="h-3 w-3 text-amber-400" />
              Est. Tax: {formatCurrency(taxSummary.estimatedTax, 0)}
              {annualizedEstTax ? ` (${annualizedEstTax})` : ''}
            </span>
          )
        )}
      </div>

      {taxDrag && (
        <div className="space-y-3 border-b border-slate-800/80 bg-emerald-950/20 px-5 py-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 text-xs font-semibold text-emerald-300">
              After-Tax Drag Active · Paid {formatCurrency(taxDrag.total_tax_paid, 0)} across{' '}
              {taxDrag.tax_payments} {taxDrag.tax_payments === 1 ? 'tax year' : 'tax years'}
            </span>
            {(taxDrag.remaining_st_loss_carryforward < -0.5 ||
              taxDrag.remaining_lt_loss_carryforward < -0.5) && (
              <span className="font-mono text-[11px] text-slate-300">
                Loss Carryforward:{' '}
                {[
                  taxDrag.remaining_st_loss_carryforward < -0.5
                    ? `${formatCurrency(Math.abs(taxDrag.remaining_st_loss_carryforward), 0)} ST`
                    : null,
                  taxDrag.remaining_lt_loss_carryforward < -0.5
                    ? `${formatCurrency(Math.abs(taxDrag.remaining_lt_loss_carryforward), 0)} LT`
                    : null,
                ]
                  .filter(Boolean)
                  .join(' / ')}
              </span>
            )}
          </div>
          <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
            <div className="rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-emerald-300/80 uppercase">
                Total Tax Paid
              </div>
              <div className="tabular-nums mt-0.5 font-mono text-sm font-bold text-emerald-200">
                {formatCurrency(taxDrag.total_tax_paid, 0)}
              </div>
            </div>
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Short-Term Tax
              </div>
              <div className="tabular-nums mt-0.5 font-mono text-sm font-semibold text-amber-300">
                {formatCurrency(taxDrag.short_term_tax_paid, 0)}
              </div>
            </div>
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Long-Term Tax
              </div>
              <div className="tabular-nums mt-0.5 font-mono text-sm font-semibold text-sky-300">
                {formatCurrency(taxDrag.long_term_tax_paid, 0)}
              </div>
            </div>
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Dividend Tax
              </div>
              <div className="tabular-nums mt-0.5 font-mono text-sm font-semibold text-slate-200">
                {formatCurrency(taxDrag.dividend_tax_paid, 0)}
              </div>
            </div>
          </div>
          <p className="text-[10px] text-slate-400">
            Deducted directly from portfolio equity each April 15 (already reflected in the chart,
            CAGR, and final value; excludes wash-sale rules and K-1 / Section 1256 character).
          </p>
        </div>
      )}

      {!hasTaxData && events.length === 0 ? (
        !taxDrag && (
          <div className="px-5 py-6 text-center text-sm text-slate-500">
            No taxable rebalance or withdrawal sales occurred during this period.
          </div>
        )
      ) : (
        <div className="space-y-3 bg-slate-950/45 px-5 py-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                Lot Method
              </span>
              <div
                role="group"
                aria-label="Tax lot method"
                className="inline-flex rounded-lg border border-slate-700/80 bg-slate-950 p-0.5 text-[11px]"
              >
                <button
                  type="button"
                  aria-pressed={lotMethod === 'fifo'}
                  onClick={() => updateInputs({ lotMethod: 'fifo' })}
                  title="First-In, First-Out: sells oldest lots first"
                  className={`rounded-md px-2 py-0.5 font-mono font-semibold transition ${
                    lotMethod === 'fifo'
                      ? 'bg-emerald-500/20 text-emerald-300'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  FIFO
                </button>
                <button
                  type="button"
                  aria-pressed={lotMethod === 'hifo'}
                  onClick={() => updateInputs({ lotMethod: 'hifo' })}
                  title="Highest-In, First-Out: sells highest cost-basis lots first"
                  className={`rounded-md px-2 py-0.5 font-mono font-semibold transition ${
                    lotMethod === 'hifo'
                      ? 'bg-emerald-500/20 text-emerald-300'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  HIFO
                </button>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-3 text-[11px] text-slate-400">
              <label className="inline-flex items-center gap-1.5">
                <span>Short-Term</span>
                <input
                  type="number"
                  min="0"
                  max="100"
                  step="0.5"
                  aria-label="Short-term tax rate"
                  value={activeInputs.shortTermRateInput}
                  onChange={(e) => updateInputs({ shortTermRateInput: e.target.value })}
                  className="tabular-nums w-16 rounded-lg border border-slate-700/80 bg-slate-950 px-2 py-1 text-right font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                />
                <span>%</span>
              </label>
              <label className="inline-flex items-center gap-1.5">
                <span>Long-Term</span>
                <input
                  type="number"
                  min="0"
                  max="100"
                  step="0.5"
                  aria-label="Long-term tax rate"
                  value={activeInputs.longTermRateInput}
                  onChange={(e) => updateInputs({ longTermRateInput: e.target.value })}
                  className="tabular-nums w-16 rounded-lg border border-slate-700/80 bg-slate-950 px-2 py-1 text-right font-mono text-xs text-slate-100 focus:border-emerald-500 focus:outline-none"
                />
                <span>%</span>
              </label>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Short-Term Realized
              </div>
              <div
                className={`tabular-nums mt-0.5 font-mono text-sm font-semibold ${
                  taxSummary.shortTermGain > 0
                    ? 'text-amber-300'
                    : taxSummary.shortTermGain < 0
                      ? 'text-emerald-300'
                      : 'text-slate-200'
                }`}
              >
                {formatSignedCurrency(taxSummary.shortTermGain)}
              </div>
            </div>
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Long-Term Realized
              </div>
              <div
                className={`tabular-nums mt-0.5 font-mono text-sm font-semibold ${
                  taxSummary.longTermGain > 0
                    ? 'text-sky-300'
                    : taxSummary.longTermGain < 0
                      ? 'text-emerald-300'
                      : 'text-slate-200'
                }`}
              >
                {formatSignedCurrency(taxSummary.longTermGain)}
              </div>
            </div>
            <div className="rounded-xl border border-slate-800/80 bg-slate-900/60 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-slate-500 uppercase">
                Net Realized Gains
              </div>
              <div className="tabular-nums mt-0.5 font-mono text-sm font-semibold text-slate-100">
                {formatSignedCurrency(taxSummary.netRealizedGain)}
              </div>
            </div>
            <div className="rounded-xl border border-amber-500/30 bg-amber-500/10 px-3 py-2">
              <div className="text-[10px] font-medium tracking-wider text-amber-300/80 uppercase">
                Total Est. Tax Burden
              </div>
              <div className="tabular-nums mt-0.5 flex items-baseline gap-1.5 font-mono text-sm font-bold text-amber-200">
                <span>{formatCurrency(taxSummary.estimatedTax, 0)}</span>
                {(annualizedEstTax !== null || taxSummary.effectiveRatePct !== null) && (
                  <span className="text-[10px] font-normal text-amber-300/80">
                    (
                    {[
                      annualizedEstTax,
                      taxSummary.effectiveRatePct !== null
                        ? `${taxSummary.effectiveRatePct.toFixed(1)}% eff.`
                        : null,
                    ]
                      .filter(Boolean)
                      .join(' · ')}
                    )
                  </span>
                )}
              </div>
            </div>
          </div>

          <p className="text-[10px] text-slate-500">
            Estimates capital gains tax on rebalance &amp; withdrawal sells over the selected chart
            timeframe using {lotMethod.toUpperCase()} lots with ST/LT loss netting (excludes ongoing
            ETF dividend/interest distributions).
          </p>
        </div>
      )}
    </section>
  );
}
