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

export const KpiCard = {
  Root,
  Header,
  Value,
  Footer,
};
