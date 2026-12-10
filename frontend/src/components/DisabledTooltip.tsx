import type { ReactNode } from 'react';

interface DisabledTooltipProps {
  reason: string | null;
  align?: 'center' | 'right' | 'left';
  block?: boolean;
  children: ReactNode;
}

/**
 * Wraps a potentially disabled button/control so hovering or focusing always shows why it is
 * unavailable (native `title` tooltips are suppressed on disabled buttons by many browsers).
 */
export function DisabledTooltip({
  reason,
  align = 'center',
  block = false,
  children,
}: DisabledTooltipProps) {
  if (!reason) return <>{children}</>;

  const alignClass =
    align === 'right'
      ? 'right-0'
      : align === 'left'
        ? 'left-0'
        : 'left-1/2 -translate-x-1/2';

  return (
    <span className={`group/tip relative ${block ? 'block w-full' : 'inline-flex'}`}>
      {children}
      <span
        role="tooltip"
        className={`pointer-events-none absolute bottom-full z-30 mb-1.5 w-max max-w-64 rounded-lg border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-[11px] leading-snug font-normal text-slate-200 opacity-0 shadow-lg shadow-black/60 transition-opacity duration-150 group-hover/tip:opacity-100 group-focus-within/tip:opacity-100 ${alignClass}`}
      >
        {reason}
      </span>
    </span>
  );
}
