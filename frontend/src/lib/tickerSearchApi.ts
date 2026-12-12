import type { TickerSearchResponse, TickerSearchResult } from '../types';

const MAX_CLIENT_CACHE_ENTRIES = 64;

const searchCache = new Map<string, readonly TickerSearchResult[]>();

function isAbortError(err: unknown): boolean {
  return (
    (err instanceof DOMException && err.name === 'AbortError') ||
    (err instanceof Error && err.name === 'AbortError')
  );
}

function writeCache(key: string, results: readonly TickerSearchResult[]): void {
  if (searchCache.has(key)) {
    searchCache.delete(key);
  } else if (searchCache.size >= MAX_CLIENT_CACHE_ENTRIES) {
    const oldestKey = searchCache.keys().next().value;
    if (oldestKey !== undefined) {
      searchCache.delete(oldestKey);
    }
  }
  searchCache.set(key, results);
}

export function clearTickerSearchCache(): void {
  searchCache.clear();
}

/**
 * Queries `GET /api/search?q=<query>` with a small client-side LRU cache so backspacing and
 * re-focusing inputs never re-hit the Worker.
 */
export async function searchTickers(
  rawQuery: string,
  signal?: AbortSignal
): Promise<TickerSearchResult[]> {
  const trimmed = rawQuery.trim();
  if (!trimmed) return [];

  const cacheKey = trimmed.toLowerCase();
  const cached = searchCache.get(cacheKey);
  if (cached) {
    return [...cached];
  }

  let res: Response;
  try {
    res = await fetch(`/api/search?q=${encodeURIComponent(trimmed)}`, {
      headers: { Accept: 'application/json' },
      signal,
    });
  } catch (err) {
    if (isAbortError(err)) throw err;
    return [];
  }

  if (!res.ok) {
    return [];
  }

  try {
    const payload = (await res.json()) as Partial<TickerSearchResponse>;
    const results = Array.isArray(payload.results) ? payload.results : [];
    writeCache(cacheKey, results);
    return [...results];
  } catch (err) {
    if (isAbortError(err)) throw err;
    return [];
  }
}
