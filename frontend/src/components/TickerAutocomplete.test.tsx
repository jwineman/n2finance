import { act, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { clearRememberedTickerDisplayLabels } from '../lib/tickerSymbol';
import type { TickerSearchResult } from '../types';
import { TickerAutocomplete } from './TickerAutocomplete';

const MIXED_RESULTS: TickerSearchResult[] = [
  {
    symbol: 'HYPE32196-USD',
    display: 'HYPE',
    name: 'Hyperliquid USD',
    asset_kind: 'crypto',
    exchange: 'CCC',
  },
  {
    symbol: 'base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083',
    display: 'DRV',
    name: 'DRV (0x9d0e…d083)',
    asset_kind: 'on_chain',
    exchange: 'Base',
    liquidity_usd: 1_300_000,
  },
];

function ControlledHarness({
  initial = '',
  searchFn,
  onKeyDown,
  onCanonicalChange,
}: {
  initial?: string;
  searchFn: (query: string, signal?: AbortSignal) => Promise<TickerSearchResult[]>;
  onKeyDown?: (e: React.KeyboardEvent<HTMLInputElement>) => void;
  onCanonicalChange?: (next: string) => void;
}) {
  const [value, setValue] = useState(initial);
  return (
    <TickerAutocomplete
      aria-label="Ticker Input"
      value={value}
      onChange={(next) => {
        setValue(next);
        onCanonicalChange?.(next);
      }}
      onKeyDown={onKeyDown}
      searchFn={searchFn}
      debounceMs={250}
    />
  );
}

describe('TickerAutocomplete', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    clearRememberedTickerDisplayLabels();
  });

  it('debounces search, renders Yahoo and On-Chain badges with liquidity, writes canonical symbol, and displays clean ticker', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    const onCanonicalChange = vi.fn();
    render(<ControlledHarness searchFn={searchFn} onCanonicalChange={onCanonicalChange} />);

    const input = screen.getByRole('combobox', { name: 'Ticker Input' }) as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'drv' } });

    expect(searchFn).not.toHaveBeenCalled();

    await act(async () => {
      vi.advanceTimersByTime(250);
    });

    expect(searchFn).toHaveBeenCalledTimes(1);
    expect(searchFn).toHaveBeenCalledWith('DRV', expect.any(AbortSignal));

    expect(screen.getByText('Hyperliquid USD')).toBeTruthy();
    expect(screen.getByText('Crypto')).toBeTruthy();
    expect(screen.getByText('On-Chain')).toBeTruthy();
    expect(screen.getByText('Base')).toBeTruthy();
    expect(screen.getByText('$1.3M liq')).toBeTruthy();

    const onChainOption = screen.getByRole('option', { name: /DRV/i });
    fireEvent.mouseDown(onChainOption);

    // Stores canonical chain:address in state while displaying clean 'DRV' in the input
    expect(onCanonicalChange).toHaveBeenLastCalledWith(
      'base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083'
    );
    expect(input.value).toBe('DRV');
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('supports ArrowDown + Enter to pick an option, displays clean crypto ticker, and forwards Enter when no option is highlighted', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    const parentKeyDown = vi.fn();
    const onCanonicalChange = vi.fn();
    render(
      <ControlledHarness
        searchFn={searchFn}
        onKeyDown={parentKeyDown}
        onCanonicalChange={onCanonicalChange}
      />
    );

    const input = screen.getByRole('combobox', { name: 'Ticker Input' }) as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'hype' } });

    await act(async () => {
      vi.advanceTimersByTime(250);
    });

    // Pressing Enter before ArrowDown passes through to parent (e.g. save portfolio)
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(parentKeyDown).toHaveBeenCalledTimes(1);

    // Typing again opens suggestions; ArrowDown + Enter selects without calling parentKeyDown
    fireEvent.change(input, { target: { value: 'hype' } });
    await act(async () => {
      vi.advanceTimersByTime(250);
    });

    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });

    // Emits canonical Yahoo symbol while displaying clean 'HYPE' (no 32196, no -USD)
    expect(onCanonicalChange).toHaveBeenLastCalledWith('HYPE32196-USD');
    expect(input.value).toBe('HYPE');
    expect(parentKeyDown).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('closes dropdown on Escape without changing the typed ticker', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    render(<ControlledHarness searchFn={searchFn} />);

    const input = screen.getByRole('combobox', { name: 'Ticker Input' }) as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: 'hype' } });

    await act(async () => {
      vi.advanceTimersByTime(250);
    });
    expect(screen.getByRole('listbox')).toBeTruthy();

    fireEvent.keyDown(input, { key: 'Escape' });
    expect(screen.queryByRole('listbox')).toBeNull();
    expect(input.value).toBe('HYPE');
  });

  it('skips search calls when pasting a DexScreener URL or canonical chain:address', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    render(<ControlledHarness searchFn={searchFn} />);

    const input = screen.getByRole('combobox', { name: 'Ticker Input' }) as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, {
      target: {
        value: 'https://dexscreener.com/base/0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083',
      },
    });

    await act(async () => {
      vi.advanceTimersByTime(300);
    });

    expect(input.value).toBe('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083');
    expect(searchFn).not.toHaveBeenCalled();
  });

  it('lazily resolves an unknown saved chain:address to its clean ticker symbol on mount in edit mode', async () => {
    const searchFn = vi.fn().mockResolvedValue([
      {
        symbol: 'base:0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee',
        display: 'AERO',
        name: 'AERO (0x3f5b…a4ee)',
        asset_kind: 'on_chain',
        exchange: 'Base',
        liquidity_usd: 730_000,
      },
    ]);

    render(
      <ControlledHarness
        initial="base:0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee"
        searchFn={searchFn}
      />
    );

    const input = screen.getByRole('combobox', { name: 'Ticker Input' }) as HTMLInputElement;
    expect(input.value).toBe('base:0x3f5b…a4ee');

    await act(async () => {
      await Promise.resolve();
    });

    expect(searchFn).toHaveBeenCalledTimes(1);
    expect(searchFn).toHaveBeenCalledWith(
      '0x3f5bf3edac59d650d8fdf9657a71f2f904a3a4ee',
      expect.any(AbortSignal)
    );
    expect(input.value).toBe('AERO');
  });
});
