import { useSyncExternalStore } from 'react';
import {
  formatTickerDisplay,
  getTickerDisplayLabelsVersion,
  subscribeTickerDisplayLabels,
} from '../lib/tickerSymbol';

/**
 * Reactive subscription to remembered on-chain ticker display labels via `useSyncExternalStore`.
 * Any component calling this hook automatically re-renders when a contract address resolves.
 */
export function useTickerDisplayLabelsVersion(): number {
  return useSyncExternalStore(
    subscribeTickerDisplayLabels,
    getTickerDisplayLabelsVersion,
    getTickerDisplayLabelsVersion
  );
}

/**
 * Reactively formats a ticker symbol (traditional, Yahoo crypto, or on-chain contract address),
 * automatically updating when background label discovery remembers a human-readable symbol.
 */
export function useTickerDisplayLabel(ticker: string, coverageName?: string | null): string {
  useTickerDisplayLabelsVersion();
  return formatTickerDisplay(ticker, coverageName);
}
