import { act, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TickerSearchResult } from '../types';
import { TickerAutocomplete } from './TickerAutocomplete';

const MIXED_RESULTS: TickerSearchResult[] = [
  {
    symbol: 'HYPE32196-USD',
    display: 'HYPE32196-USD',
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
}: {
  initial?: string;
  searchFn: (query: string, signal?: AbortSignal) => Promise<TickerSearchResult[]>;
  onKeyDown?: (e: React.KeyboardEvent<HTMLInputElement>) => void;
}) {
  const [value, setValue] = useState(initial);
  return (
    <TickerAutocomplete
      aria-label="Ticker Input"
      value={value}
      onChange={setValue}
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
  });

  it('debounces search, renders Yahoo and On-Chain badges with liquidity, and writes canonical symbol on click', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    render(<ControlledHarness searchFn={searchFn} />);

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

    expect(input.value).toBe('base:0x9d0e8f5b25384c7310cb8c6ae32c8fbeb645d083');
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('supports ArrowDown + Enter to pick an option and forwards Enter when no option is highlighted', async () => {
    const searchFn = vi.fn().mockResolvedValue(MIXED_RESULTS);
    const parentKeyDown = vi.fn();
    render(<ControlledHarness searchFn={searchFn} onKeyDown={parentKeyDown} />);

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

    expect(input.value).toBe('HYPE32196-USD');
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
});
