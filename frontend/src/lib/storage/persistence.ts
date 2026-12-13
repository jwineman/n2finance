import type { AllocationInput, Portfolio, PortfolioSlice, Strategy } from '../../types';
import { getStorage } from '../../utils';
import { normalizeTickerSymbol } from '../tickerSymbol';
import {
  isValidPortfolio,
  MAX_SAVED_PORTFOLIOS,
  normalizePortfolio,
  PORTFOLIOS_STORAGE_KEY,
} from '../domain/portfolio';
import {
  dedupeStrategies,
  dedupeStrategyValues,
  isValidStrategy,
  MAX_SAVED_STRATEGIES,
  normalizeStrategy,
  STRATEGIES_STORAGE_KEY,
  type DedupeStrategiesResult,
} from '../domain/strategy';

export interface LoadStrategiesResult extends DedupeStrategiesResult {
  /** Maps any legacy `{ id, spec }` wrapper ID -> its normalized immutable Strategy value for one-time portfolio migration. */
  legacyById: Map<string, Strategy>;
}

function isLegacyWrappedStrategy(raw: unknown): raw is { id: string; spec: Strategy } {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return typeof c.id === 'string' && c.id.startsWith('strat-') && isValidStrategy(c.spec);
}

export function loadStrategiesWithMigration(storage?: Storage): LoadStrategiesResult {
  const store = getStorage(storage);
  if (!store) return { strategies: [], legacyById: new Map(), changed: false };
  try {
    const raw = store.getItem(STRATEGIES_STORAGE_KEY);
    if (!raw) return { strategies: [], legacyById: new Map(), changed: false };
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return { strategies: [], legacyById: new Map(), changed: false };

    const unwrapped: Strategy[] = [];
    const legacyById = new Map<string, Strategy>();
    let migratedWrapper = false;

    for (const entry of parsed.slice(0, MAX_SAVED_STRATEGIES)) {
      if (isValidStrategy(entry)) {
        unwrapped.push(entry);
      } else if (isLegacyWrappedStrategy(entry)) {
        const clean = normalizeStrategy(entry.spec);
        legacyById.set(entry.id, clean);
        unwrapped.push(clean);
        migratedWrapper = true;
      }
    }

    const deduped = dedupeStrategies(unwrapped);
    return {
      strategies: deduped.strategies,
      legacyById,
      changed: migratedWrapper || deduped.changed,
    };
  } catch {
    return { strategies: [], legacyById: new Map(), changed: false };
  }
}

export function loadStrategies(storage?: Storage): Strategy[] {
  return loadStrategiesWithMigration(storage).strategies;
}

export function persistStrategies(items: readonly Strategy[], storage?: Storage): void {
  const store = getStorage(storage);
  if (!store) return;
  try {
    store.setItem(STRATEGIES_STORAGE_KEY, JSON.stringify(items.slice(0, MAX_SAVED_STRATEGIES)));
  } catch {
    // Ignore storage quota or private-browsing errors
  }
}

function isValidAllocation(raw: unknown): raw is AllocationInput {
  if (!raw || typeof raw !== 'object') return false;
  const candidate = raw as Record<string, unknown>;
  return (
    typeof candidate.ticker === 'string' &&
    candidate.ticker.trim().length > 0 &&
    typeof candidate.weight === 'number' &&
    Number.isFinite(candidate.weight) &&
    candidate.weight > 0
  );
}

interface LegacyPortfolioRecord {
  id: string;
  name: string;
  allocations: AllocationInput[];
  slices?: Array<
    | { kind: 'ticker'; symbol: string; weight: number }
    | { kind: 'portfolio'; portfolio_id: string; weight: number }
  >;
  native_strategies?: Strategy[];
  native_strategy_ids?: string[];
}

function isLegacyPortfolioSlice(
  raw: unknown
): raw is
  | { kind: 'ticker'; symbol: string; weight: number }
  | { kind: 'portfolio'; portfolio_id: string; weight: number } {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  if (typeof c.weight !== 'number' || !Number.isFinite(c.weight) || c.weight <= 0) return false;
  if (c.kind === 'ticker') {
    return typeof c.symbol === 'string' && c.symbol.trim().length > 0;
  }
  if (c.kind === 'portfolio') {
    return typeof c.portfolio_id === 'string' && c.portfolio_id.startsWith('saved-');
  }
  return false;
}

function isLegacyPortfolioRecord(raw: unknown): raw is LegacyPortfolioRecord {
  if (!raw || typeof raw !== 'object') return false;
  const c = raw as Record<string, unknown>;
  return (
    typeof c.id === 'string' &&
    c.id.startsWith('saved-') &&
    typeof c.name === 'string' &&
    c.name.trim().length > 0 &&
    Array.isArray(c.allocations) &&
    c.allocations.length > 0 &&
    c.allocations.every(isValidAllocation) &&
    (c.slices === undefined ||
      (Array.isArray(c.slices) && c.slices.length > 0 && c.slices.every(isLegacyPortfolioSlice)))
  );
}

function migrateLegacyPortfolios(
  records: readonly LegacyPortfolioRecord[],
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): Portfolio[] {
  const byId = new Map(records.map((r) => [r.id, r]));

  function resolveLegacy(
    rec: LegacyPortfolioRecord,
    ancestry: Set<string>,
    depth: number
  ): Portfolio | null {
    if (depth > 8) return null;
    const rawSlices =
      rec.slices && rec.slices.length > 0
        ? rec.slices
        : rec.allocations.map((a) => ({
            kind: 'ticker' as const,
            symbol: normalizeTickerSymbol(a.ticker),
            weight: a.weight,
          }));

    const slices: PortfolioSlice[] = [];
    for (const s of rawSlices) {
      if (s.kind === 'ticker') {
        slices.push({
          kind: 'ticker',
          symbol: normalizeTickerSymbol(s.symbol),
          weight: s.weight,
        });
      } else {
        if (ancestry.has(s.portfolio_id)) return null;
        const child = byId.get(s.portfolio_id);
        if (!child) return null;
        const nextAncestry = new Set(ancestry);
        nextAncestry.add(child.id);
        const resolvedChild = resolveLegacy(child, nextAncestry, depth + 1);
        if (!resolvedChild) return null;
        slices.push({ kind: 'portfolio', portfolio: resolvedChild, weight: s.weight });
      }
    }

    let strategies: Strategy[] = [];
    if (Array.isArray(rec.native_strategies) && rec.native_strategies.every(isValidStrategy)) {
      strategies = dedupeStrategyValues(rec.native_strategies);
    } else if (Array.isArray(rec.native_strategy_ids) && legacyStrategiesById) {
      const resolved: Strategy[] = [];
      for (const sid of rec.native_strategy_ids) {
        if (typeof sid === 'string') {
          const hit = legacyStrategiesById.get(sid);
          if (hit) resolved.push(hit);
        }
      }
      strategies = dedupeStrategyValues(resolved);
    }

    return normalizePortfolio({
      name: rec.name.trim(),
      slices,
      ...(strategies.length > 0 ? { strategies } : {}),
    });
  }

  const out: Portfolio[] = [];
  for (const rec of records) {
    const resolved = resolveLegacy(rec, new Set([rec.id]), 0);
    if (resolved) out.push(resolved);
  }
  return out;
}

export function loadPortfoliosWithMigration(
  storage?: Storage,
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): { portfolios: Portfolio[]; migrated: boolean } {
  const store = getStorage(storage);
  if (!store) return { portfolios: [], migrated: false };
  try {
    const raw = store.getItem(PORTFOLIOS_STORAGE_KEY);
    if (!raw) return { portfolios: [], migrated: false };
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return { portfolios: [], migrated: false };

    const bounded = parsed.slice(0, MAX_SAVED_PORTFOLIOS);
    const hasLegacy = bounded.some(
      (entry) =>
        entry !== null &&
        typeof entry === 'object' &&
        ('id' in entry ||
          'allocations' in entry ||
          'native_strategy_ids' in entry ||
          'native_strategies' in entry)
    );

    if (hasLegacy) {
      const legacyRecords = bounded.filter(isLegacyPortfolioRecord);
      const modernRecords = bounded
        .filter((e) => !isLegacyPortfolioRecord(e) && isValidPortfolio(e))
        .map((p) => normalizePortfolio(p as Portfolio));
      const migratedList = [
        ...migrateLegacyPortfolios(legacyRecords, legacyStrategiesById),
        ...modernRecords,
      ];
      return { portfolios: migratedList, migrated: true };
    }

    const portfolios = bounded.filter((e) => isValidPortfolio(e)).map((p) => normalizePortfolio(p));
    return { portfolios, migrated: false };
  } catch {
    return { portfolios: [], migrated: false };
  }
}

export function loadPortfolios(
  storage?: Storage,
  legacyStrategiesById?: ReadonlyMap<string, Strategy>
): Portfolio[] {
  return loadPortfoliosWithMigration(storage, legacyStrategiesById).portfolios;
}

export function persistPortfolios(items: readonly Portfolio[], storage?: Storage): void {
  const store = getStorage(storage);
  if (!store) return;
  try {
    store.setItem(PORTFOLIOS_STORAGE_KEY, JSON.stringify(items.slice(0, MAX_SAVED_PORTFOLIOS)));
  } catch {
    // Ignore storage quota or private-browsing errors so the backtest UI stays usable
  }
}
