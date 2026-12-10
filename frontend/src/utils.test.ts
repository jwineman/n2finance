import { describe, expect, it } from 'vitest';
import { formatCurrency, formatPct, formatRatio } from './utils';

describe('formatting utilities', () => {
  it('formats percentages with optional leading plus sign', () => {
    expect(formatPct(0.1518)).toBe('15.18%');
    expect(formatPct(0.1518, 2, true)).toBe('+15.18%');
    expect(formatPct(-0.1234, 2, true)).toBe('-12.34%');
    expect(formatPct(0, 1, true)).toBe('0.0%');
  });

  it('formats USD currency values cleanly', () => {
    expect(formatCurrency(10000)).toBe('$10,000');
    expect(formatCurrency(19655.4, 0)).toBe('$19,655');
    expect(formatCurrency(1234.56, 2)).toBe('$1,234.56');
  });

  it('formats ratios to two decimal places', () => {
    expect(formatRatio(1.136)).toBe('1.14');
    expect(formatRatio(-0.25)).toBe('-0.25');
  });
});
