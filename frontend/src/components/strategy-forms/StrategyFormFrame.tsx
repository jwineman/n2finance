import { Check, Plus } from 'lucide-react';
import type { ReactNode } from 'react';
import { formatStrategyName, strategyKey } from '../../lib/strategyStore';
import type { Strategy } from '../../types';
import { DisabledTooltip } from '../DisabledTooltip';

export interface StrategySubFormProps {
  readonly strategies: readonly Strategy[];
  readonly onSave: (strategy: Strategy) => void;
}

export function resolveNumericField(
  raw: string,
  parsed: number,
  isValid: boolean,
  fallback: number,
  usePlaceholderDefaults: boolean
): number | null {
  if (raw.trim().length > 0) return isValid ? parsed : null;
  return usePlaceholderDefaults ? fallback : null;
}

export function withCanonicalName(draft: Strategy): Strategy {
  return {
    ...draft,
    name: formatStrategyName(draft),
  };
}

interface StrategyFormFrameProps {
  readonly strategies: readonly Strategy[];
  readonly currentStrategy: Strategy | null;
  readonly previewStrategy: Strategy | null;
  readonly hasValidationError: boolean;
  readonly onSave: (strategy: Strategy) => void;
  readonly children: ReactNode;
}

/**
 * Shared composition shell for every strategy category sub-form:
 * renders the canonical Name preview above `children` and the duplicate guard + Save button below,
 * computing all validation state purely during render with zero `useEffect` state sync.
 */
export function StrategyFormFrame({
  strategies,
  currentStrategy,
  previewStrategy,
  hasValidationError,
  onSave,
  children,
}: StrategyFormFrameProps) {
  const effectivePreview = currentStrategy ?? previewStrategy;
  const currentKey = currentStrategy ? strategyKey(currentStrategy) : null;
  const previewKey = effectivePreview ? strategyKey(effectivePreview) : null;
  const deterministicName = currentStrategy ? currentStrategy.name : null;
  const previewName = effectivePreview ? effectivePreview.name : null;
  const isDuplicate =
    currentKey !== null && strategies.some((s) => strategyKey(s) === currentKey);
  const isPreviewDuplicate =
    !isDuplicate && previewKey !== null && strategies.some((s) => strategyKey(s) === previewKey);
  const canSave = currentStrategy !== null && !isDuplicate;

  const saveDisabledReason = canSave
    ? null
    : isDuplicate
      ? `${deterministicName} is already saved — change parameters to create a new strategy.`
      : hasValidationError
        ? 'Fix the parameter validation error above before saving.'
        : isPreviewDuplicate
          ? `${previewName} is already saved — enter different parameters to create a new strategy.`
          : 'Enter strategy parameters above to save.';

  return (
    <>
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

      {children}

      {isDuplicate && (
        <p className="text-xs text-amber-400">
          {deterministicName} is already saved — change parameters to create a new strategy.
        </p>
      )}

      <DisabledTooltip reason={saveDisabledReason} block>
        <button
          type="button"
          onClick={() => {
            if (canSave && currentStrategy) {
              onSave(currentStrategy);
            }
          }}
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
    </>
  );
}
