import type { AllocationInput, Portfolio, PortfolioSlice, Strategy } from '../../types';
import { normalizeName } from '../../utils';
import { normalizeTickerSymbol } from '../tickerSymbol';
import {
  dedupeStrategyValues,
  formatShortStrategyTag,
  isValidStrategy,
  strategyKey,
  strategyPhaseRank,
  upsertStrategy,
} from './strategy';

export const PORTFOLIOS_STORAGE_KEY = 'portfolio-backtester:saved-portfolios:v1';
export const MAX_SAVED_PORTFOLIOS = 12;
const MAX_RESOLVE_DEPTH = 8;

function isValidPortfolioSlice(raw: unknown, depth: number): raw is PortfolioSlice {
  if (depth > MAX_RESOLVE_DEPTH || !raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (typeof c.weight !== 'number' || !Number.isFinite(c.weight) || c.weight <= 0) return false;
  if (c.kind === 'ticker') {
    return typeof c.symbol === 'string' && c.symbol.trim().length > 0;
  }
  if (c.kind === 'portfolio') {
    return isValidPortfolio(c.portfolio, depth + 1);
  }
  return false;
}

export function isValidPortfolio(raw: unknown, depth = 0): raw is Portfolio {
  if (depth > MAX_RESOLVE_DEPTH || !raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return (
    typeof c.name === 'string' &&
    c.name.trim().length > 0 &&
    Array.isArray(c.slices) &&
    c.slices.length > 0 &&
    c.slices.every((s) => isValidPortfolioSlice(s, depth)) &&
    (c.strategies === undefined ||
      (Array.isArray(c.strategies) && c.strategies.every(isValidStrategy)))
  );
}

/**
 * Normalizes a `Portfolio` tree: trims names, uppercases ticker symbols, deduplicates strategies,
 * and omits empty `strategies` arrays so values are canonical everywhere.
 */
export function normalizePortfolio(portfolio: Portfolio): Portfolio {
  const slices: PortfolioSlice[] = portfolio.slices.map((slice) =>
    slice.kind === 'ticker'
      ? { kind: 'ticker', symbol: normalizeTickerSymbol(slice.symbol), weight: slice.weight }
      : { kind: 'portfolio', portfolio: normalizePortfolio(slice.portfolio), weight: slice.weight }
  );
  const strategies = dedupeStrategyValues(portfolio.strategies ?? []);
  return {
    name: portfolio.name.trim() || 'Custom Portfolio',
    slices,
    ...(strategies.length > 0 ? { strategies } : {}),
  };
}

/**
 * Deterministic, order-independent recursive signature of a `Portfolio`'s structure and built-in
 * strategies (ignoring cosmetic names so renames keep the same structural identity).
 */
export function portfolioSignature(
  portfolio: Pick<Portfolio, 'slices' | 'strategies'>
): string {
  const sliceSig = portfolio.slices
    .map((s) =>
      s.kind === 'portfolio'
        ? `p:(${portfolioSignature(s.portfolio)}):${Number(s.weight.toFixed(4))}`
        : `t:${normalizeTickerSymbol(s.symbol)}:${Number(s.weight.toFixed(4))}`
    )
    .sort()
    .join('|');
  const stratList = portfolio.strategies ?? [];
  const stratSig =
    stratList.length > 0 ? `::ns:${stratList.map(strategyKey).sort().join(',')}` : '';
  return `${sliceSig}${stratSig}`;
}

/** Canonical content-based identity key for an immutable `Portfolio` value. */
export function portfolioKey(portfolio: Pick<Portfolio, 'slices' | 'strategies'>): string {
  return portfolioSignature(portfolio);
}

/** Returns true if `portfolio` or any nested sub-portfolio matches `targetKey`. */
export function portfolioContainsKey(portfolio: Portfolio, targetKey: string): boolean {
  if (portfolioKey(portfolio) === targetKey) return true;
  return portfolio.slices.some(
    (s) => s.kind === 'portfolio' && portfolioContainsKey(s.portfolio, targetKey)
  );
}

/** Returns true if `portfolio` (or any nested sub-portfolio / inline slice) uses `targetStrategyKey`. */
export function portfolioUsesStrategy(portfolio: Portfolio, targetStrategyKey: string): boolean {
  if (portfolio.strategies?.some((s) => strategyKey(s) === targetStrategyKey)) {
    return true;
  }
  return portfolio.slices.some(
    (s) => s.kind === 'portfolio' && portfolioUsesStrategy(s.portfolio, targetStrategyKey)
  );
}

/** Returns all portfolios in `portfolios` that reference `targetStrategyKey` directly or recursively. */
export function portfoliosUsingStrategy(
  portfolios: readonly Portfolio[],
  targetStrategyKey: string
): Portfolio[] {
  return portfolios.filter((p) => portfolioUsesStrategy(p, targetStrategyKey));
}

/** Returns all other portfolios in `portfolios` that nest `targetPortfolioKey` inside their slices. */
export function portfoliosUsingPortfolio(
  portfolios: readonly Portfolio[],
  targetPortfolioKey: string
): Portfolio[] {
  return portfolios.filter(
    (p) =>
      portfolioKey(p) !== targetPortfolioKey &&
      p.slices.some(
        (s) => s.kind === 'portfolio' && portfolioContainsKey(s.portfolio, targetPortfolioKey)
      )
  );
}

/** Immutably replaces any portfolio node matching `targetKey` inside `portfolio` with `replacement`. */
export function replacePortfolioInTree(
  portfolio: Portfolio,
  targetKey: string,
  replacement: Portfolio
): Portfolio {
  if (portfolioKey(portfolio) === targetKey) {
    return normalizePortfolio(replacement);
  }
  let changed = false;
  const nextSlices: PortfolioSlice[] = portfolio.slices.map((slice) => {
    if (slice.kind !== 'portfolio') return slice;
    const nextChild = replacePortfolioInTree(slice.portfolio, targetKey, replacement);
    if (nextChild !== slice.portfolio) {
      changed = true;
      return { ...slice, portfolio: nextChild };
    }
    return slice;
  });
  return changed ? { ...portfolio, slices: nextSlices } : portfolio;
}

/**
 * Derives effective leaf ticker allocations directly from a portfolio's canonical `slices` tree.
 */
export function computePortfolioLeafAllocations(
  portfolio: Pick<Portfolio, 'slices'>
): AllocationInput[] {
  return computeEffectiveLeafAllocations(portfolio.slices);
}

export function computeEffectiveLeafAllocations(
  slices: readonly PortfolioSlice[]
): AllocationInput[] {
  const totals = new Map<string, number>();

  function walk(nodeSlices: readonly PortfolioSlice[], scale: number, depth: number): void {
    if (depth > MAX_RESOLVE_DEPTH) return;
    for (const slice of nodeSlices) {
      if (!Number.isFinite(slice.weight) || slice.weight <= 0) continue;
      const scaled = scale * slice.weight;
      if (slice.kind === 'ticker') {
        const sym = normalizeTickerSymbol(slice.symbol);
        if (!sym) continue;
        totals.set(sym, (totals.get(sym) ?? 0) + scaled);
      } else {
        walk(slice.portfolio.slices, scaled / 100, depth + 1);
      }
    }
  }

  walk(slices, 1, 0);
  return Array.from(totals.entries())
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([ticker, weight]) => ({ ticker, weight: Number(weight.toFixed(4)) }));
}

/** Formats `PORTFOLIO_NAME` + abbreviated strategy tags in canonical phase order. */
export function formatPortfolioDisplayName(
  baseName: string,
  strategies: readonly Strategy[]
): string {
  const cleanBase = baseName.trim() || 'Custom Portfolio';
  if (strategies.length === 0) return cleanBase;
  const ordered = [...strategies].sort((a, b) => strategyPhaseRank(a) - strategyPhaseRank(b));
  const suffix = ordered.map(formatShortStrategyTag).join(' ');
  if (cleanBase.toLowerCase().endsWith(suffix.toLowerCase())) {
    return cleanBase;
  }
  return `${cleanBase} ${suffix}`;
}

/**
 * Returns true when a nested portfolio is an inline single-ticker strategy wrapper
 * (100% of one ticker named after that ticker, with slice-level strategies) rather than
 * a standalone reusable saved sub-portfolio.
 */
export function isInlineTickerPortfolio(portfolio: Portfolio): boolean {
  if (portfolio.slices.length !== 1) return false;
  const only = portfolio.slices[0];
  if (only.kind !== 'ticker') return false;
  return (
    Math.abs(only.weight - 100) <= 0.01 &&
    normalizeTickerSymbol(portfolio.name) === normalizeTickerSymbol(only.symbol) &&
    (portfolio.strategies?.length ?? 0) > 0
  );
}

export function upsertPortfolio(
  existing: readonly Portfolio[],
  input: Portfolio
): { items: Portfolio[]; saved: Portfolio } {
  const clean = normalizePortfolio(input);
  const normalizedTarget = normalizeName(clean.name);
  const existingIdx = existing.findIndex((item) => normalizeName(item.name) === normalizedTarget);

  if (existingIdx >= 0) {
    const items = existing.map((item, idx) => (idx === existingIdx ? clean : item));
    return { items, saved: clean };
  }

  const items = [...existing, clean].slice(-MAX_SAVED_PORTFOLIOS);
  return { items, saved: clean };
}

export interface DedupePortfoliosResult {
  portfolios: Portfolio[];
  changed: boolean;
}

/**
 * Collapses duplicate portfolios that share the exact same `(slices, strategies)` content key.
 */
export function dedupePortfolios(existing: readonly Portfolio[]): DedupePortfoliosResult {
  const unique: Portfolio[] = [];
  const seen = new Set<string>();
  let changed = false;

  for (const portfolio of existing) {
    const clean = normalizePortfolio(portfolio);
    const key = portfolioKey(clean);
    if (seen.has(key)) {
      changed = true;
      continue;
    }
    seen.add(key);
    unique.push(clean);
  }

  return { portfolios: unique, changed };
}

export type SavePortfolioResult =
  | {
      ok: true;
      items: Portfolio[];
      saved: Portfolio;
      created: boolean;
      replacedKey: string | null;
    }
  | { ok: false; error: string };

/**
 * Saves an immutable `Portfolio` using `(name, slices, strategies)` uniqueness:
 * - Same name AND identical slices + strategies -> reuses existing (no duplicate).
 * - Same name AND different slices or strategies -> error requiring a distinct name.
 * - Different name AND identical slices + strategies -> error pointing to the existing portfolio.
 * - Different name AND same slices with DIFFERENT strategies -> allowed.
 * - When `editingKey` is given, replaces that entry immutably and cascades into any parent portfolios
 *   referencing it as a nested sub-portfolio.
 */
export function savePortfolioByAllocationKey(
  existing: readonly Portfolio[],
  input: Portfolio,
  editingKey?: string | null
): SavePortfolioResult {
  const clean = normalizePortfolio(input);
  const targetKey = portfolioKey(clean);

  const editIdx = editingKey ? existing.findIndex((p) => portfolioKey(p) === editingKey) : -1;
  if (editIdx >= 0 && editingKey) {
    const others = existing.filter((_, idx) => idx !== editIdx);
    const sameNameConflict = others.find(
      (p) => normalizeName(p.name) === normalizeName(clean.name)
    );
    if (sameNameConflict) {
      const sameSig = portfolioKey(sameNameConflict) === targetKey;
      return {
        ok: false,
        error: sameSig
          ? `An identical portfolio ("${sameNameConflict.name}") already exists with the same allocations and built-in strategies.`
          : `A portfolio named "${clean.name}" already exists with different allocations or built-in strategies. Choose a different name.`,
      };
    }

    const identicalOther = others.find((p) => portfolioKey(p) === targetKey);
    if (identicalOther) {
      return {
        ok: false,
        error: `An identical portfolio ("${identicalOther.name}") already exists with the same allocations and built-in strategies.`,
      };
    }

    const items = existing.map((item, idx) =>
      idx === editIdx ? clean : replacePortfolioInTree(item, editingKey, clean)
    );
    return { ok: true, items, saved: clean, created: false, replacedKey: editingKey };
  }

  const sameNameEntries = existing.filter(
    (p) => normalizeName(p.name) === normalizeName(clean.name)
  );
  if (sameNameEntries.length > 0) {
    const exactMatch = sameNameEntries.find((p) => portfolioKey(p) === targetKey);
    if (exactMatch) {
      return {
        ok: true,
        items: [...existing],
        saved: exactMatch,
        created: false,
        replacedKey: null,
      };
    }
    return {
      ok: false,
      error: `A portfolio named "${clean.name}" already exists with different allocations or built-in strategies. Choose a different name.`,
    };
  }

  const identicalExisting = existing.find((p) => portfolioKey(p) === targetKey);
  if (identicalExisting) {
    return {
      ok: false,
      error: `An identical portfolio ("${identicalExisting.name}") already exists with the same allocations and built-in strategies.`,
    };
  }

  const items = [...existing, clean].slice(-MAX_SAVED_PORTFOLIOS);
  return { ok: true, items, saved: clean, created: true, replacedKey: null };
}

export function removePortfolio(existing: readonly Portfolio[], targetKey: string): Portfolio[] {
  return existing.filter((item) => portfolioKey(item) !== targetKey);
}

/**
 * Imports a portfolio into `existing`, returning any structurally identical portfolio verbatim,
 * or appending a numeric suffix (`"Name 2"`, `"Name 3"`, ...) when the name conflicts with a
 * different structure.
 */
export function importOrDedupePortfolio(
  existing: readonly Portfolio[],
  candidate: Portfolio
): { items: Portfolio[]; portfolio: Portfolio } {
  const clean = normalizePortfolio(candidate);
  const targetKey = portfolioKey(clean);
  const identical = existing.find((p) => portfolioKey(p) === targetKey);
  if (identical) {
    return { items: [...existing], portfolio: identical };
  }

  const saveAttempt = savePortfolioByAllocationKey(existing, clean);
  if (saveAttempt.ok) {
    return { items: saveAttempt.items, portfolio: saveAttempt.saved };
  }

  let suffix = 2;
  let candidateName = `${clean.name} ${suffix}`;
  while (existing.some((p) => normalizeName(p.name) === normalizeName(candidateName))) {
    suffix += 1;
    candidateName = `${clean.name} ${suffix}`;
  }
  const upserted = upsertPortfolio(existing, {
    ...clean,
    name: candidateName,
  });
  return { items: upserted.items, portfolio: upserted.saved };
}

export interface NestedBuiltInStrategy {
  /** Hierarchical sleeve path (e.g. `"KISS"`, `"VT"`, or `"KISS › IBIT"`). */
  readonly scope: string;
  readonly strategy: Strategy;
}

/**
 * Recursively collects all built-in strategies attached to nested sub-portfolios and inline
 * single-ticker sleeves inside `portfolio` (excluding `portfolio`'s own root `strategies`).
 */
export function collectNestedBuiltInStrategies(
  portfolio: Pick<Portfolio, 'slices'>
): NestedBuiltInStrategy[] {
  const out: NestedBuiltInStrategy[] = [];

  function walk(slices: readonly PortfolioSlice[], prefix: string, depth: number): void {
    if (depth > MAX_RESOLVE_DEPTH) return;
    for (const slice of slices) {
      if (slice.kind !== 'portfolio') continue;
      const child = slice.portfolio;
      const label =
        isInlineTickerPortfolio(child) && child.slices[0].kind === 'ticker'
          ? child.slices[0].symbol
          : child.name;
      const scope = prefix ? `${prefix} › ${label}` : label;
      for (const strategy of child.strategies ?? []) {
        out.push({ scope, strategy });
      }
      walk(child.slices, scope, depth + 1);
    }
  }

  walk(portfolio.slices, '', 0);
  return out;
}

export function importSharedPortfolioSpec(
  spec: Portfolio,
  meta: {
    overlay_strategies?: readonly Strategy[];
  },
  initialPortfolios: readonly Portfolio[],
  initialStrategies: readonly Strategy[]
): {
  portfolios: Portfolio[];
  strategies: Strategy[];
  portfolio: Portfolio;
  overlayStrategies: Strategy[];
} {
  let portfolios = [...initialPortfolios];
  let strategies = [...initialStrategies];
  const hasExplicitOverlayField = meta.overlay_strategies !== undefined;

  function importNode(
    node: Portfolio,
    isRoot: boolean
  ): {
    portfolio: Portfolio;
    rootLegacyOverlays: Strategy[];
  } {
    const nodeStrategies: Strategy[] = [];
    for (const strat of node.strategies ?? []) {
      const res = upsertStrategy(strategies, strat);
      strategies = res.items;
      nodeStrategies.push(res.saved);
    }

    const slices: PortfolioSlice[] = [];
    for (const slice of node.slices) {
      if (slice.kind === 'ticker') {
        slices.push({
          kind: 'ticker',
          symbol: normalizeTickerSymbol(slice.symbol),
          weight: slice.weight,
        });
      } else {
        const child = importNode(slice.portfolio, false);
        slices.push({
          kind: 'portfolio',
          portfolio: child.portfolio,
          weight: slice.weight,
        });
      }
    }

    const nativeStrategies = !isRoot || hasExplicitOverlayField ? nodeStrategies : [];
    const rootLegacyOverlays = isRoot && !hasExplicitOverlayField ? nodeStrategies : [];

    const candidate: Portfolio = normalizePortfolio({
      name: node.name,
      slices,
      ...(nativeStrategies.length > 0 ? { strategies: nativeStrategies } : {}),
    });

    if (!isRoot && isInlineTickerPortfolio(candidate)) {
      return { portfolio: candidate, rootLegacyOverlays };
    }

    const imported = importOrDedupePortfolio(portfolios, candidate);
    portfolios = imported.items;
    return { portfolio: imported.portfolio, rootLegacyOverlays };
  }

  const rootRes = importNode(spec, true);
  const overlayStrategies: Strategy[] = [...rootRes.rootLegacyOverlays];
  if (meta.overlay_strategies) {
    for (const overlay of meta.overlay_strategies) {
      const res = upsertStrategy(strategies, overlay);
      strategies = res.items;
      overlayStrategies.push(res.saved);
    }
  }

  return {
    portfolios,
    strategies,
    portfolio: rootRes.portfolio,
    overlayStrategies,
  };
}
