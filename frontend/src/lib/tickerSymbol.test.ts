import { afterEach, describe, expect, it } from 'vitest';
import {
  clearRememberedTickerDisplayLabels,
  formatTickerDisplay,
  getTickerDisplayLabelsVersion,
  hasRememberedTickerDisplayLabel,
  isValidTickerSymbol,
  normalizeTickerInputOnChange,
  normalizeTickerSymbol,
  parseOnChainTickerInput,
  rememberTickerDisplayLabel,
  rememberTickerDisplayLabelsFromCoverage,
  subscribeTickerDisplayLabels,
} from './tickerSymbol';

describe('tickerSymbol', () => {
  afterEach(() => {
    clearRememberedTickerDisplayLabels();
  });
  it('validates and normalizes traditional tickers and on-chain chain:address inputs', () => {
    expect(isValidTickerSymbol('SPY')).toBe(true);
    expect(isValidTickerSymbol('btc-usd')).toBe(true);
    expect(isValidTickerSymbol('^IRX')).toBe(true);
    expect(isValidTickerSymbol('IDX-SGCTA')).toBe(false);
    expect(isValidTickerSymbol('..')).toBe(false);

    expect(normalizeTickerSymbol('Base:0x7afE438411ee3959C7De6f7fB76bf9C769320bA3')).toBe(
      'base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3'
    );
    expect(isValidTickerSymbol('Base:0x7afE438411ee3959C7De6f7fB76bf9C769320bA3')).toBe(true);

    // Preserves exact Base58 case for Solana mints
    expect(normalizeTickerSymbol('sol:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v')).toBe(
      'solana:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v'
    );
    expect(isValidTickerSymbol('sol:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v')).toBe(true);

    // Supports Robinhood Chain and 32-byte Uniswap v4 pool IDs
    expect(normalizeTickerSymbol('rh:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca')).toBe(
      'robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca'
    );
    expect(
      isValidTickerSymbol(
        'base:0x7f36b7889aaf2268e8a39865f02451c102bf9070d94569034fc011d6349d9dd8'
      )
    ).toBe(true);

    // Rejects unknown chains or invalid addresses
    expect(isValidTickerSymbol('fantom:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3')).toBe(false);
    expect(isValidTickerSymbol('base:0x1234')).toBe(false);
    expect(isValidTickerSymbol('solana:00000000000000000000000000000000')).toBe(false);
  });

  it('auto-parses pasted DexScreener and GeckoTerminal URLs into canonical chain:address', () => {
    const dexUrl = 'https://dexscreener.com/base/0x135bb6b7f4480cc698b0483182e780253db19f87?tab=tx';
    expect(parseOnChainTickerInput(dexUrl)?.canonical).toBe(
      'base:0x135bb6b7f4480cc698b0483182e780253db19f87'
    );
    expect(normalizeTickerInputOnChange(dexUrl)).toBe(
      'base:0x135bb6b7f4480cc698b0483182e780253db19f87'
    );

    const gtUrl =
      'https://www.geckoterminal.com/robinhood/pools/0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca';
    expect(normalizeTickerInputOnChange(gtUrl)).toBe(
      'robinhood:0x52e65b17fb6e5ba00ed806f37afcd2daa50271ca'
    );

    // Typing partial solana: keeps case intact; typing regular tickers uppercases
    expect(normalizeTickerInputOnChange('solana:EPjFW')).toBe('solana:EPjFW');
    expect(normalizeTickerInputOnChange('spy')).toBe('SPY');

    // Rejects untrusted URLs
    expect(
      isValidTickerSymbol('https://evil.example/base/0x135bb6b7f4480cc698b0483182e780253db19f87')
    ).toBe(false);
  });

  it('formats on-chain tickers cleanly for UI badges using coverage name or shortened address', () => {
    expect(formatTickerDisplay('SPY', 'SPDR S&P 500 ETF')).toBe('SPY');
    expect(
      formatTickerDisplay(
        'base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3',
        'BLOCKTRONICS (Base)'
      )
    ).toBe('BLOCKTRONICS');
    expect(formatTickerDisplay('base:0x7afe438411ee3959c7de6f7fb76bf9c769320ba3')).toBe(
      'base:0x7afe…0ba3'
    );
  });

  it('strips -USD currency pairs and Yahoo CMC numeric IDs and uses remembered on-chain labels', () => {
    expect(formatTickerDisplay('BTC-USD')).toBe('BTC');
    expect(formatTickerDisplay('ETH-USD')).toBe('ETH');
    expect(formatTickerDisplay('SOL-USD')).toBe('SOL');
    expect(formatTickerDisplay('HYPE32196-USD')).toBe('HYPE');
    expect(formatTickerDisplay('DRV35014-USD')).toBe('DRV');
    expect(formatTickerDisplay('1INCH-USD')).toBe('1INCH');
    expect(formatTickerDisplay('C98-USD')).toBe('C98');
    expect(formatTickerDisplay('BRK.B')).toBe('BRK.B');

    rememberTickerDisplayLabel('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083', 'DRV');
    expect(hasRememberedTickerDisplayLabel('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083')).toBe(
      true
    );
    expect(formatTickerDisplay('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083')).toBe('DRV');

    // Hydrates on-chain display labels directly from backend ticker_coverage metadata
    rememberTickerDisplayLabelsFromCoverage([
      {
        ticker: 'base:0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee',
        name: 'AERO (Base)',
      },
    ]);
    expect(formatTickerDisplay('base:0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee')).toBe('AERO');
  });

  it('notifies reactive subscribers when remembered labels change and skips duplicate writes', () => {
    const notifications: number[] = [];
    const unsubscribe = subscribeTickerDisplayLabels(() => {
      notifications.push(getTickerDisplayLabelsVersion());
    });

    rememberTickerDisplayLabel('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083', 'DRV');
    rememberTickerDisplayLabel('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083', 'DRV');
    expect(notifications).toHaveLength(1);

    rememberTickerDisplayLabel('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083', 'DRV2');
    expect(notifications).toHaveLength(2);
    expect(notifications[1]).toBeGreaterThan(notifications[0]);

    unsubscribe();
  });
});
