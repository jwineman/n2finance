import { ArrowUpDown } from 'lucide-react';
import { useMemo, useState } from 'react';
import type { CommonBacktestView, PerformanceMetrics } from '../types';
import { formatCurrency, formatPct, formatRatio, resolveEntryColors } from '../utils';

interface MetricsTableProps {
  data: CommonBacktestView;
  hidden: Record<string, boolean>;
  selectedKey: string;
  onSelect: (key: string) => void;
  isMoneyWeighted?: boolean;
  className?: string;
}

interface RowItem {
  key: string;
  label: string;
  subtitle: string;
  color: string;
  isPortfolio: boolean;
  sameWindow: boolean;
  windowLabel?: string;
  expense_ratio_pct: number | null;
  metrics: PerformanceMetrics;
}

type SortKey =
  | 'cagr'
  | 'dividend_yield'
  | 'annualized_volatility'
  | 'max_drawdown'
  | 'sharpe_ratio'
  | 'total_return'
  | 'final_value'
  | 'expense_ratio_pct';

export function MetricsTable({
  data,
  hidden,
  selectedKey,
  onSelect,
  isMoneyWeighted = false,
  className = 'overflow-hidden rounded-2xl border border-slate-800/90 bg-slate-900/75 shadow-xl shadow-black/30',
}: MetricsTableProps) {
  const [sortKey, setSortKey] = useState<SortKey>('sharpe_ratio');
  const [sortAsc, setSortAsc] = useState(false);

  const baseRows: RowItem[] = useMemo(() => {
    const entryColors = resolveEntryColors(data.entries);
    return data.entries
      .map((entry) => ({
        key: entry.ticker,
        label: entry.label,
        subtitle: entry.description,
        color: entryColors.get(entry.ticker) ?? '#94a3b8',
        isPortfolio: entry.kind === 'backtest',
        sameWindow: entry.same_window,
        windowLabel: !entry.same_window ? `${entry.start_date} → ${entry.end_date}` : undefined,
        expense_ratio_pct: entry.expense_ratio_pct,
        metrics: entry.metrics,
      }))
      .filter((r) => !hidden[r.key]);
  }, [data, hidden]);

  const rows = useMemo(() => {
    return [...baseRows].sort((a, b) => {
      if (sortKey === 'expense_ratio_pct') {
        const av = a.expense_ratio_pct;
        const bv = b.expense_ratio_pct;
        if (av == null && bv == null) return 0;
        if (av == null) return 1;
        if (bv == null) return -1;
        return sortAsc ? av - bv : bv - av;
      }
      if (sortKey === 'dividend_yield') {
        const av = a.metrics.dividend_yield ?? 0;
        const bv = b.metrics.dividend_yield ?? 0;
        return sortAsc ? av - bv : bv - av;
      }
      const av = a.metrics[sortKey];
      const bv = b.metrics[sortKey];
      return sortAsc ? av - bv : bv - av;
    });
  }, [baseRows, sortKey, sortAsc]);

  // Identify best value in each metric column among visible rows
  const best = useMemo(() => {
    if (baseRows.length === 0) {
      return {
        maxCagr: NaN,
        maxDividend: NaN,
        minVol: NaN,
        bestDd: NaN,
        maxSharpe: NaN,
        maxTotal: NaN,
        minEr: NaN,
      };
    }
    const maxCagr = Math.max(...baseRows.map((r) => r.metrics.cagr));
    const maxDividend = Math.max(...baseRows.map((r) => r.metrics.dividend_yield ?? 0));
    const minVol = Math.min(...baseRows.map((r) => r.metrics.annualized_volatility));
    const bestDd = Math.max(...baseRows.map((r) => r.metrics.max_drawdown)); // closest to 0
    const maxSharpe = Math.max(...baseRows.map((r) => r.metrics.sharpe_ratio));
    const maxTotal = Math.max(...baseRows.map((r) => r.metrics.total_return));
    const validErs = baseRows
      .map((r) => r.expense_ratio_pct)
      .filter((v): v is number => v !== null && Number.isFinite(v));
    const minEr = validErs.length > 0 ? Math.min(...validErs) : NaN;
    return { maxCagr, maxDividend, minVol, bestDd, maxSharpe, maxTotal, minEr };
  }, [baseRows]);

  const handleSort = (key: SortKey) => {
    if (sortKey === key) {
      setSortAsc((prev) => !prev);
    } else {
      setSortKey(key);
      // Lower volatility & lower expense ratio are better by default
      setSortAsc(key === 'annualized_volatility' || key === 'expense_ratio_pct');
    }
  };

  const renderHeader = (label: string, key: SortKey) => (
    <th className="px-4 py-3 text-right text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
      <button
        type="button"
        onClick={() => handleSort(key)}
        className="inline-flex items-center gap-1 transition hover:text-slate-100"
      >
        {label}
        <ArrowUpDown
          className={`h-3 w-3 ${sortKey === key ? 'text-emerald-400' : 'text-slate-600'}`}
        />
      </button>
    </th>
  );

  return (
    <div className={className}>
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-800/80 px-5 py-4">
        <div>
          <h3 className="text-sm font-semibold tracking-wide text-slate-100 uppercase">
            Performance vs. Benchmarks
          </h3>
          <p className="mt-0.5 text-xs text-slate-400">
            Click any row to inspect in KPI cards above · {data.start_date} to {data.end_date} (
            {data.years.toFixed(2)} yrs)
            {isMoneyWeighted ? ' · Money-Weighted (XIRR & dollar drawdown for DCA portfolios)' : ''}
          </p>
        </div>
      </div>

      <div className="overflow-x-auto">
        {rows.length === 0 ? (
          <div className="px-5 py-8 text-center text-sm text-slate-500">
            Enable at least one strategy on the Chart tab to compare Growth of{' '}
            {formatCurrency(data.initial_capital, 0)}.
          </div>
        ) : (
        <table
          aria-label="Performance vs. Benchmarks"
          className="w-full min-w-[940px] border-collapse text-left"
        >
          <thead>
            <tr className="border-b border-slate-800/80 bg-slate-950/60">
              <th className="px-5 py-3 text-[11px] font-semibold tracking-wider text-slate-400 uppercase">
                Portfolio / Benchmark
              </th>
              {renderHeader(isMoneyWeighted ? 'CAGR / XIRR' : 'CAGR', 'cagr')}
              {renderHeader('Dividend Yield', 'dividend_yield')}
              {renderHeader('Ann. Volatility', 'annualized_volatility')}
              {renderHeader('Max Drawdown', 'max_drawdown')}
              {renderHeader('Sharpe', 'sharpe_ratio')}
              {renderHeader('Total Return', 'total_return')}
              {renderHeader('Final Value', 'final_value')}
              {renderHeader('Expense Ratio', 'expense_ratio_pct')}
            </tr>
          </thead>
          <tbody className="divide-y divide-slate-800/60">
            {rows.map((row) => {
              const m = row.metrics;
              const dividendYield = m.dividend_yield ?? 0;
              const isBestCagr = Math.abs(m.cagr - best.maxCagr) < 1e-9;
              const isBestDividend =
                best.maxDividend > 0 && Math.abs(dividendYield - best.maxDividend) < 1e-9;
              const isBestVol = Math.abs(m.annualized_volatility - best.minVol) < 1e-9;
              const isBestDd = Math.abs(m.max_drawdown - best.bestDd) < 1e-9;
              const isBestSharpe = Math.abs(m.sharpe_ratio - best.maxSharpe) < 1e-9;
              const isBestTotal = Math.abs(m.total_return - best.maxTotal) < 1e-9;
              const isBestEr =
                row.expense_ratio_pct !== null &&
                !Number.isNaN(best.minEr) &&
                Math.abs(row.expense_ratio_pct - best.minEr) < 1e-9;

              const isSelected = row.key === selectedKey;

              return (
                <tr
                  key={row.key}
                  onClick={() => onSelect(row.key)}
                  className={`cursor-pointer transition ${
                    isSelected
                      ? 'bg-emerald-500/[0.12] hover:bg-emerald-500/[0.16]'
                      : row.isPortfolio
                        ? 'bg-slate-800/30 hover:bg-slate-800/55'
                        : 'hover:bg-slate-800/40'
                  }`}
                >
                  <td className="px-5 py-3.5">
                    <div className="flex items-start gap-2.5">
                      <span
                        className="mt-1.5 h-2.5 w-2.5 shrink-0 rounded-full"
                        style={{ backgroundColor: row.color }}
                      />
                      <div>
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-mono text-sm font-semibold text-slate-100">
                            {row.label}
                          </span>
                          {isSelected && (
                            <span className="rounded bg-sky-500/20 px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-sky-300 uppercase">
                              Selected
                            </span>
                          )}
                          {row.isPortfolio && (
                            <span className="rounded bg-emerald-500/20 px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-emerald-300 uppercase">
                              Your Mix
                            </span>
                          )}
                          {!row.sameWindow && row.windowLabel && (
                            <span className="rounded bg-amber-500/15 px-1.5 py-0.5 font-mono text-[10px] text-amber-300">
                              {row.windowLabel}
                            </span>
                          )}
                        </div>
                        <p className="mt-0.5 text-xs text-slate-400">{row.subtitle}</p>
                      </div>
                    </div>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <span
                      className={`font-semibold ${
                        isBestCagr
                          ? 'text-emerald-400'
                          : m.cagr >= 0
                            ? 'text-slate-100'
                            : 'text-rose-400'
                      }`}
                    >
                      {formatPct(m.cagr, 2, true)}
                    </span>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <span
                      className={
                        isBestDividend
                          ? 'font-semibold text-emerald-400'
                          : 'text-slate-300'
                      }
                    >
                      {formatPct(dividendYield, 2)}
                    </span>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <span
                      className={
                        isBestVol
                          ? 'font-semibold text-emerald-400'
                          : 'text-slate-300'
                      }
                    >
                      {formatPct(m.annualized_volatility, 2)}
                    </span>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <div
                      className={
                        isBestDd
                          ? 'font-semibold text-emerald-400'
                          : 'text-rose-400'
                      }
                    >
                      {formatPct(m.max_drawdown, 2)}
                    </div>
                    <div className="text-[10px] text-slate-500">
                      {m.max_drawdown_peak_date} → {m.max_drawdown_trough_date}
                    </div>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <span
                      className={`inline-block rounded-md px-2 py-0.5 font-semibold ${
                        isBestSharpe
                          ? 'bg-emerald-500/15 text-emerald-300'
                          : 'text-slate-100'
                      }`}
                    >
                      {formatRatio(m.sharpe_ratio)}
                    </span>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm">
                    <span
                      className={
                        isBestTotal
                          ? 'font-semibold text-emerald-400'
                          : m.total_return >= 0
                            ? 'text-slate-200'
                            : 'text-rose-400'
                      }
                    >
                      {formatPct(m.total_return, 2, true)}
                    </span>
                  </td>

                  <td className="tabular-nums px-4 py-3.5 text-right font-mono text-sm font-medium text-slate-100">
                    {formatCurrency(m.final_value, 0)}
                  </td>

                  <td className="tabular-nums px-5 py-3.5 text-right font-mono text-sm">
                    {row.expense_ratio_pct !== null ? (
                      <span
                        className={
                          isBestEr
                            ? 'font-semibold text-emerald-400'
                            : 'text-slate-300'
                        }
                      >
                        {row.expense_ratio_pct.toFixed(2)}%
                      </span>
                    ) : (
                      <span className="text-slate-500">—</span>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        )}
      </div>
    </div>
  );
}
