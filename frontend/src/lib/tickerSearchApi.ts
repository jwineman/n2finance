import type { TickerSearchResponse, TickerSearchResult } from '../types';

const MAX_CLIENT_CACHE_ENTRIES = 64;
const CLIENT_CACHE_TTL_MS = 5 * 60 * 1000;

interface CacheEntry {
  readonly results: readonly TickerSearchResult[];
  readonly expiresAt: number;
}

const searchCache = new Map<string, CacheEntry>();
const inFlightSearches = new Map<string, Promise<readonly TickerSearchResult[]>>();

function isAbortError(err: unknown): boolean {
  return (
    (err instanceof DOMException && err.name === 'AbortError') ||
    (err instanceof Error && err.name === 'AbortError')
  );
}

function makeAbortError(): Error {
  const err = new Error('The operation was aborted.');
  err.name = 'AbortError';
  return err;
}

function readCache(key: string): readonly TickerSearchResult[] | null {
  const entry = searchCache.get(key);
  if (!entry) return null;
  if (Date.now() > entry.expiresAt) {
    searchCache.delete(key);
    return null;
  }
  return entry.results;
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
  searchCache.set(key, {
    results,
    expiresAt: Date.now() + CLIENT_CACHE_TTL_MS,
  });
}

function withCallerAbort<T>(promise: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(makeAbortError());
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(makeAbortError());
    signal.addEventListener('abort', onAbort, { once: true });
    promise.then(
      (value) => {
        signal.removeEventListener('abort', onAbort);
        resolve(value);
      },
      (err) => {
        signal.removeEventListener('abort', onAbort);
        reject(err);
      }
    );
  });
}

export function clearTickerSearchCache(): void {
  searchCache.clear();
  inFlightSearches.clear();
}

/**
 * Queries `GET /api/search?q=<query>` with:
 * - TTL-bounded client-side LRU cache (5 min, max 64 entries) so backspacing & re-focusing skip the Worker.
 * - In-flight promise deduplication so concurrent inputs resolving the same query/address share one HTTP call.
 */
export async function searchTickers(
  rawQuery: string,
  signal?: AbortSignal
): Promise<TickerSearchResult[]> {
  const trimmed = rawQuery.trim();
  if (!trimmed) return [];
  if (signal?.aborted) throw makeAbortError();

  const cacheKey = trimmed.toLowerCase();
  const cached = readCache(cacheKey);
  if (cached) {
    return [...cached];
  }

  let shared = inFlightSearches.get(cacheKey);
  if (!shared) {
    shared = (async (): Promise<readonly TickerSearchResult[]> => {
      try {
        const res = await fetch(`/api/search?q=${encodeURIComponent(trimmed)}`, {
          headers: { Accept: 'application/json' },
        });
        if (!res.ok) {
          return [];
        }
        const payload = (await res.json()) as Partial<TickerSearchResponse>;
        const results = Array.isArray(payload.results) ? payload.results : [];
        writeCache(cacheKey, results);
        return results;
      } catch (err) {
        if (isAbortError(err)) throw err;
        return [];
      } finally {
        inFlightSearches.delete(cacheKey);
      }
    })();
    inFlightSearches.set(cacheKey, shared);
  }

  const results = await withCallerAbort(shared, signal);
  return [...results];
}
