import { describe, expect, it } from 'vitest';
import { GRAPH_BENCHMARK_SERIES } from './chartUrlState';
import {
  BENCHMARK_SERIES_COLORS,
  CUSTOM_PORTFOLIO_PALETTE,
  DARK_CHART_BG_HEX,
  resolveSeriesColorMap,
  savedPortfolioColor,
} from './seriesColors';

function hexToRgb(hex: string): [number, number, number] {
  const clean = hex.replace('#', '');
  return [
    Number.parseInt(clean.slice(0, 2), 16),
    Number.parseInt(clean.slice(2, 4), 16),
    Number.parseInt(clean.slice(4, 6), 16),
  ];
}

function relativeLuminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex).map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(hexA: string, hexB: string): number {
  const l1 = Math.max(relativeLuminance(hexA), relativeLuminance(hexB));
  const l2 = Math.min(relativeLuminance(hexA), relativeLuminance(hexB));
  return (l1 + 0.05) / (l2 + 0.05);
}

function rgbToHsl(hex: string): { h: number; s: number; l: number } {
  const [r, g, b] = hexToRgb(hex).map((c) => c / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;
  const l = (max + min) / 2;
  if (d === 0) return { h: 0, s: 0, l };
  const s = d / (1 - Math.abs(2 * l - 1));
  let h = 0;
  if (max === r) h = ((g - b) / d) % 6;
  else if (max === g) h = (b - r) / d + 2;
  else h = (r - g) / d + 4;
  return { h: (h * 60 + 360) % 360, s, l };
}

function hueDistance(h1: number, h2: number): number {
  const diff = Math.abs(h1 - h2) % 360;
  return Math.min(diff, 360 - diff);
}

describe('seriesColors color theory & uniqueness', () => {
  it('assigns strictly unique colors across all built-in benchmarks and custom portfolios', () => {
    const builtInKeys = GRAPH_BENCHMARK_SERIES.map((s) => s.key);
    const customKeys = Array.from({ length: 20 }, (_, i) => `saved-${i + 1}`);
    const allKeys = [...builtInKeys, ...customKeys];

    const colorMap = resolveSeriesColorMap(allKeys);
    const values = allKeys.map((k) => colorMap[k].toLowerCase());

    expect(new Set(values).size).toBe(allKeys.length);
  });

  it('keeps chromatic built-in benchmarks separated by at least 35 degrees on the hue wheel', () => {
    const builtInKeys = GRAPH_BENCHMARK_SERIES.map((s) => s.key);
    const chromatic = builtInKeys
      .map((key) => ({ key, hex: BENCHMARK_SERIES_COLORS[key], hsl: rgbToHsl(BENCHMARK_SERIES_COLORS[key]) }))
      .filter((entry) => entry.hsl.s >= 0.25);

    for (let i = 0; i < chromatic.length; i++) {
      for (let j = i + 1; j < chromatic.length; j++) {
        const dist = hueDistance(chromatic[i].hsl.h, chromatic[j].hsl.h);
        expect(
          dist,
          `Expected ${chromatic[i].key} (${chromatic[i].hex}) and ${chromatic[j].key} (${chromatic[j].hex}) to be >= 35° apart, got ${dist.toFixed(1)}°`
        ).toBeGreaterThanOrEqual(35);
      }
    }
  });

  it('maintains WCAG >= 4.5:1 contrast on the dark chart canvas for every palette color', () => {
    const allHexes = [
      ...Object.values(BENCHMARK_SERIES_COLORS),
      ...CUSTOM_PORTFOLIO_PALETTE,
      savedPortfolioColor(25),
    ];

    for (const hex of allHexes) {
      const ratio = contrastRatio(hex, DARK_CHART_BG_HEX);
      expect(ratio, `Expected ${hex} contrast >= 4.5:1, got ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);
    }
  });
});
