import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TickerSearchResult } from '../types';
import { clearTickerSearchCache, searchTickers } from './tickerSearchApi';

const SAMPLE_RESULTS: TickerSearchResult[] = [
  {
    symbol: 'HYPE32196-USD',
    display: 'HYPE32196-USD',
    name: 'Hyperliquid USD',
    asset_kind: 'crypto',
    exchange: 'CCC',
  },
];

describe('searchTickers', () => {
  beforeEach(() => {
    clearTickerSearchCache();
    vi.restoreAllMocks();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('fetches /api/search with encoded query and caches repeated lookups case-insensitively', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({ query: 'hype', results: SAMPLE_RESULTS }),
    });
    vi.stubGlobal('fetch', fetchMock);

    const first = await searchTickers('  HYPE  ');
    const second = await searchTickers('hype');

    expect(first).toEqual(SAMPLE_RESULTS);
    expect(second).toEqual(SAMPLE_RESULTS);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/search?q=HYPE',
      expect.objectContaining({ headers: { Accept: 'application/json' } })
    );
  });

  it('returns empty results without caching when backend returns an error status', async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({ ok: false, status: 503 })
      .mockResolvedValueOnce({
        ok: true,
        json: async () => ({ query: 'VTI', results: SAMPLE_RESULTS }),
      });
    vi.stubGlobal('fetch', fetchMock);

    expect(await searchTickers('VTI')).toEqual([]);
    expect(await searchTickers('VTI')).toEqual(SAMPLE_RESULTS);
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it('rethrows AbortError so cancelled requests do not overwrite active results', async () => {
    const abortErr = new DOMException('Aborted', 'AbortError');
    const fetchMock = vi.fn().mockRejectedValue(abortErr);
    vi.stubGlobal('fetch', fetchMock);

    await expect(searchTickers('DRV')).rejects.toThrow('Aborted');
  });

  it('deduplicates concurrent in-flight requests for the same query', async () => {
    const deferred: { resolve: ((value: unknown) => void) | null } = { resolve: null };
    const fetchMock = vi.fn().mockImplementation(
      () =>
        new Promise((resolve) => {
          deferred.resolve = resolve;
        })
    );
    vi.stubGlobal('fetch', fetchMock);

    const p1 = searchTickers('HYPE');
    const p2 = searchTickers('hype');
    expect(fetchMock).toHaveBeenCalledTimes(1);

    deferred.resolve?.({
      ok: true,
      json: async () => ({ query: 'hype', results: SAMPLE_RESULTS }),
    });

    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1).toEqual(SAMPLE_RESULTS);
    expect(r2).toEqual(SAMPLE_RESULTS);
  });
});
