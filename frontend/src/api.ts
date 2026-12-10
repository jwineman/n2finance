import type {
  BacktestRequest,
  BacktestResponse,
  BenchmarksResponse,
  RiskFreeRate,
} from './types';

async function parseResponse<T>(res: Response): Promise<T> {
  const text = await res.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    throw new Error(`Unexpected response from server (HTTP ${res.status})`);
  }

  if (!res.ok) {
    const errMsg =
      typeof data === 'object' && data !== null && 'error' in data
        ? String((data as { error: unknown }).error)
        : `Request failed with HTTP ${res.status}`;
    throw new Error(errMsg);
  }
  return data as T;
}

export async function runBacktest(req: BacktestRequest): Promise<BacktestResponse> {
  const res = await fetch('/api/backtest', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(req),
  });
  return parseResponse<BacktestResponse>(res);
}

export async function fetchBenchmarks(params?: {
  initial_capital?: number;
  risk_free_rate?: RiskFreeRate;
}): Promise<BenchmarksResponse> {
  const query = new URLSearchParams();
  if (params?.initial_capital !== undefined) {
    query.set('initial_capital', String(params.initial_capital));
  }
  if (params?.risk_free_rate) {
    query.set('risk_free_mode', params.risk_free_rate.kind);
    if (params.risk_free_rate.kind === 'fixed') {
      query.set('risk_free_rate_pct', String(params.risk_free_rate.rate_pct));
    }
  }
  const qs = query.toString();
  const res = await fetch(qs ? `/api/benchmarks?${qs}` : '/api/benchmarks');
  return parseResponse<BenchmarksResponse>(res);
}
