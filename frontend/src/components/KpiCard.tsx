import type { ReactNode } from 'react';

interface KpiCardRootProps {
  children: ReactNode;
}

function Root({ children }: KpiCardRootProps) {
  return (
    <div className="rounded-2xl border border-slate-800/90 bg-slate-900/75 p-4 shadow-lg shadow-black/20">
      {children}
    </div>
  );
}

interface KpiCardHeaderProps {
  label: string;
  icon: ReactNode;
}

function Header({ label, icon }: KpiCardHeaderProps) {
  return (
    <div className="flex items-center justify-between text-xs font-medium text-slate-400">
      <span>{label}</span>
      {icon}
    </div>
  );
}

type ValueTone = 'neutral' | 'positive' | 'negative';

const TONE_CLASSES: Record<ValueTone, string> = {
  neutral: 'text-slate-100',
  positive: 'text-emerald-400',
  negative: 'text-rose-400',
};

interface KpiCardValueProps {
  tone?: ValueTone;
  children: ReactNode;
}

function Value({ tone = 'neutral', children }: KpiCardValueProps) {
  return (
    <div className={`tabular-nums mt-2 font-mono text-2xl font-bold ${TONE_CLASSES[tone]}`}>
      {children}
    </div>
  );
}

interface KpiCardFooterProps {
  children: ReactNode;
}

function Footer({ children }: KpiCardFooterProps) {
  return (
    <div className="mt-1 flex items-center justify-between text-[11px] text-slate-400">
      {children}
    </div>
  );
}

interface KpiCardComparisonProps {
  benchmarkLabel: string;
  benchmarkValue: string;
  delta: string;
  tone: ValueTone;
  title?: string;
}

const DELTA_BADGE_CLASSES: Record<ValueTone, string> = {
  neutral: 'bg-slate-800/80 text-slate-300',
  positive: 'bg-emerald-500/15 text-emerald-400',
  negative: 'bg-rose-500/15 text-rose-400',
};

function Comparison({
  benchmarkLabel,
  benchmarkValue,
  delta,
  tone,
  title,
}: KpiCardComparisonProps) {
  return (
    <div
      title={title}
      className="mt-2.5 flex items-center justify-between gap-2 border-t border-slate-800/70 pt-2 font-mono text-[11px]"
    >
      <span className="truncate text-slate-400">
        vs {benchmarkLabel} {benchmarkValue}
      </span>
      <span
        className={`tabular-nums shrink-0 rounded-md px-1.5 py-0.5 font-semibold ${DELTA_BADGE_CLASSES[tone]}`}
      >
        {delta}
      </span>
    </div>
  );
}

function ComparisonPlaceholder({ label = 'Benchmark baseline' }: { label?: string }) {
  return (
    <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-slate-800/70 pt-2 font-mono text-[11px] text-slate-500">
      <span className="truncate">{label}</span>
      <span className="tabular-nums shrink-0 rounded-md bg-slate-800/50 px-1.5 py-0.5 font-semibold text-slate-500">
        —
      </span>
    </div>
  );
}

export const KpiCard = {
  Root,
  Header,
  Value,
  Footer,
  Comparison,
  ComparisonPlaceholder,
};
