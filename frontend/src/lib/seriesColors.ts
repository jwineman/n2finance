import type { BenchmarkSeriesKey } from './chartUrlState';

/** Dark slate chart canvas used for WCAG contrast verification. */
export const DARK_CHART_BG_HEX = '#0b1120';

/**
 * Color-theory palette for built-in chart benchmarks on dark slate (`#0b1120`).
 *
 * Chromatic benchmarks are spaced >= 40° apart around the hue wheel with high
 * luminance (>= 4.5:1 WCAG contrast) so no two lines ever visually collide:
 * - Sky Blue (213°), Pure Neutral Silver, Bright Gold-Yellow (48°), Electric Violet (255°)
 */
export const BENCHMARK_SERIES_COLORS: Record<BenchmarkSeriesKey, string> = {
  VT: '#60a5fa',  // 213° Sky Blue
  AOR: '#d4d4d8', // Neutral Crisp Silver (60/40 reference)
  SPY: '#facc15', //  48° Bright Gold-Yellow
  QQQ: '#a78bfa', // 255° Electric Violet
};

/**
 * Curated colors for user-defined / saved portfolios, prioritized by maximum
 * perceptual distance from the built-in benchmarks (strictly disjoint hexes).
 *
 * Top slots form high-contrast triads with the market benchmarks:
 * Emerald (160°), Coral Red (351°), Orchid Magenta (296°), Vivid Lime (93°),
 * Electric Cyan (188°), Tangerine Orange (25°), etc.
 */
export const CUSTOM_PORTFOLIO_PALETTE: readonly string[] = [
  '#10b981', // 160° Emerald (hero custom portfolio #1)
  '#fb7185', // 351° Coral Red
  '#e879f9', // 296° Orchid Magenta
  '#84e635', //  93° Vivid Lime-Chartreuse
  '#22d3ee', // 188° Electric Cyan
  '#fb923c', //  25° Tangerine Orange
  '#f472b6', // 330° Flamingo Pink
  '#4ade80', // 142° Spring Mint
  '#38bdf8', // 199° Glacier Blue
  '#c084fc', // 270° Amethyst
  '#fde047', //  53° Lemon Gold
  '#2dd4bf', // 173° Turquoise Teal
];

export const SERIES_COLORS: Record<string, string> = {
  portfolio: CUSTOM_PORTFOLIO_PALETTE[0],
  ...BENCHMARK_SERIES_COLORS,
  BETA: '#f87171',
};

const CUSTOM_BENCHMARK_FALLBACK_COLORS: readonly string[] = [
  '#94a3b8', // Neutral Slate
  '#38bdf8', // Glacier Sky
  '#fbbf24', // Warm Amber
  '#c084fc', // Soft Amethyst
  '#2dd4bf', // Cool Teal
  '#f87171', // Soft Coral
];

/** Returns a deterministic, high-contrast color for any benchmark ticker (known or custom). */
export function benchmarkSeriesColor(ticker: string, customIndex = 0): string {
  const fixed = SERIES_COLORS[ticker.trim().toUpperCase()];
  if (fixed) return fixed;
  return CUSTOM_BENCHMARK_FALLBACK_COLORS[
    Math.max(0, customIndex) % CUSTOM_BENCHMARK_FALLBACK_COLORS.length
  ];
}

const RESERVED_BENCHMARK_HEXES = new Set(
  Object.values(BENCHMARK_SERIES_COLORS).map((hex) => hex.toLowerCase())
);

function hslToHex(h: number, s: number, l: number): string {
  const hue = ((h % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1));
  const m = l - c / 2;
  let r = 0;
  let g = 0;
  let b = 0;
  if (hue < 60) [r, g, b] = [c, x, 0];
  else if (hue < 120) [r, g, b] = [x, c, 0];
  else if (hue < 180) [r, g, b] = [0, c, x];
  else if (hue < 240) [r, g, b] = [0, x, c];
  else if (hue < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];

  const toHex = (v: number) =>
    Math.round((v + m) * 255)
      .toString(16)
      .padStart(2, '0');
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

/**
 * Generates high-contrast dark-mode chart colors stepping by the golden angle (137.508°)
 * whenever more custom portfolios exist than slots in `CUSTOM_PORTFOLIO_PALETTE`.
 */
function goldenAngleHex(step: number): string {
  const hue = (160 + (step + 1) * 137.508) % 360;
  return hslToHex(hue, 0.78, 0.68);
}

export function savedPortfolioColor(
  index: number,
  used: ReadonlySet<string> = RESERVED_BENCHMARK_HEXES
): string {
  if (index < CUSTOM_PORTFOLIO_PALETTE.length) {
    const candidate = CUSTOM_PORTFOLIO_PALETTE[index];
    if (!used.has(candidate.toLowerCase())) {
      return candidate;
    }
  }
  let step = Math.max(0, index - CUSTOM_PORTFOLIO_PALETTE.length);
  while (step < 500) {
    const candidate = goldenAngleHex(step);
    if (!used.has(candidate.toLowerCase())) {
      return candidate;
    }
    step += 1;
  }
  return CUSTOM_PORTFOLIO_PALETTE[index % CUSTOM_PORTFOLIO_PALETTE.length];
}

/**
 * Assigns a guaranteed-unique color to every series key in `keys`,
 * honoring built-in benchmark anchors first and filling custom series in priority order.
 */
export function resolveSeriesColorMap(keys: readonly string[]): Record<string, string> {
  const result: Record<string, string> = {};
  const used = new Set<string>();

  for (const key of keys) {
    const fixed = BENCHMARK_SERIES_COLORS[key as BenchmarkSeriesKey];
    if (fixed) {
      result[key] = fixed;
      used.add(fixed.toLowerCase());
    }
  }

  let customIdx = 0;
  for (const key of keys) {
    if (result[key]) continue;
    const color = savedPortfolioColor(customIdx, used);
    result[key] = color;
    used.add(color.toLowerCase());
    customIdx += 1;
  }

  return result;
}
