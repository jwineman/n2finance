//! Pure, I/O-free 800x420 Open Graph PNG equity-curve renderer.
//!
//! Renders a dark-mode portfolio growth chart directly in Rust (compiling to both native and
//! `wasm32-unknown-unknown`) using anti-aliased thick line segments, a crisp 5x7 bitmap font,
//! and standard zlib-compressed RGB PNG encoding.

use crate::og_overlay::{OgOverlay, OverlaySource, TrendRegime, build_overlay};
use crate::share::{ChartQuery, ChartScale};
use backtester_core::backtest::{self, RISK_FREE_RATE_TICKER, RiskFreeSchedule};
use backtester_core::benchmarks::{benchmark_color_hex, benchmark_label};
use backtester_core::error::BacktestError;
use backtester_core::market_data::MarketData;
use backtester_core::models::{PortfolioResult, RiskFreeRate};
use miniz_oxide::deflate::compress_to_vec_zlib;
use std::collections::BTreeMap;

pub const OG_WIDTH: u32 = 800;
pub const OG_HEIGHT: u32 = 420;
/// Upper bound on unique market tickers loaded by a single `/api/og-chart.png` request.
pub const MAX_OG_TICKERS: usize = 20;

/// RGB color triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[must_use]
    pub const fn from_hex(hex: u32) -> Self {
        Self(
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        )
    }
}

/// Custom portfolio palette matching `frontend/src/lib/seriesColors.ts`.
pub const CUSTOM_SERIES_PALETTE: &[Rgb] = &[
    Rgb::from_hex(0x10b981), // emerald
    Rgb::from_hex(0x38bdf8), // sky
    Rgb::from_hex(0xf472b6), // pink
    Rgb::from_hex(0x2dd4bf), // teal
    Rgb::from_hex(0xf59e0b), // amber
    Rgb::from_hex(0xc084fc), // purple
    Rgb::from_hex(0xfb7185), // rose
    Rgb::from_hex(0xa3e635), // lime
];

/// Returns the chart color for a built-in benchmark ticker.
#[must_use]
pub fn benchmark_color(ticker: &str) -> Rgb {
    Rgb::from_hex(benchmark_color_hex(ticker))
}

/// One aligned series plotted on the Open Graph chart.
#[derive(Debug, Clone)]
pub struct OgSeries {
    pub label: String,
    pub color: Rgb,
    pub values: Vec<f64>,
    pub cagr: f64,
    pub sharpe: f64,
    pub is_primary: bool,
    /// Strategy-filter overlay (trend shading or rebalance pins) drawn for this series.
    pub overlay: OgOverlay,
}

/// Complete input specification for rendering an 800x420 Open Graph PNG.
#[derive(Debug, Clone)]
pub struct OgChartInput {
    pub title: String,
    pub dates: Vec<String>,
    pub series: Vec<OgSeries>,
    pub scale: ChartScale,
    /// Name of the strategy filter shown in the subtitle when an overlay is active.
    pub strategy_label: Option<String>,
}

const BG_OUTER: Rgb = Rgb::from_hex(0x060a12);
const CARD_BG: Rgb = Rgb::from_hex(0x0b1120);
const CARD_BORDER: Rgb = Rgb::from_hex(0x1e293b);
const GRID_COLOR: Rgb = Rgb::from_hex(0x1e293b);
const AXIS_COLOR: Rgb = Rgb::from_hex(0x334155);
const TITLE_COLOR: Rgb = Rgb::from_hex(0xf1f5f9);
const SUBTITLE_COLOR: Rgb = Rgb::from_hex(0x94a3b8);
const LEGEND_TEXT_COLOR: Rgb = Rgb::from_hex(0xe2e8f0);
const BRAND_ACCENT: Rgb = Rgb::from_hex(0x10b981);

#[derive(Debug, Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>, // RGB row-major
}

impl Canvas {
    fn new(width: usize, height: usize, bg: Rgb) -> Self {
        let mut pixels = vec![0u8; width * height * 3];
        for chunk in pixels.as_chunks_mut::<3>().0 {
            chunk[0] = bg.0;
            chunk[1] = bg.1;
            chunk[2] = bg.2;
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    #[cfg(test)]
    fn pixel(&self, x: usize, y: usize) -> Rgb {
        let idx = (y * self.width + x) * 3;
        Rgb(self.pixels[idx], self.pixels[idx + 1], self.pixels[idx + 2])
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, color: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || alpha <= 0.0 {
            return;
        }
        let a = alpha.min(1.0);
        let idx = ((y as usize) * self.width + (x as usize)) * 3;
        if a >= 0.999 {
            self.pixels[idx] = color.0;
            self.pixels[idx + 1] = color.1;
            self.pixels[idx + 2] = color.2;
        } else {
            let inv = 1.0 - a;
            self.pixels[idx] =
                (f32::from(color.0) * a + f32::from(self.pixels[idx]) * inv).round() as u8;
            self.pixels[idx + 1] =
                (f32::from(color.1) * a + f32::from(self.pixels[idx + 1]) * inv).round() as u8;
            self.pixels[idx + 2] =
                (f32::from(color.2) * a + f32::from(self.pixels[idx + 2]) * inv).round() as u8;
        }
    }

    fn fill_rounded_rect(&mut self, rect: Rect, radius: i32, fill: Rgb, border: Option<Rgb>) {
        let Rect { x: x0, y: y0, w, h } = rect;
        if w <= 0 || h <= 0 {
            return;
        }
        let r_i = radius.min(w / 2).min(h / 2).max(0);
        let r = r_i as f32;
        let x1 = x0 + w - 1;
        let y1 = y0 + h - 1;
        let inner_x0 = x0 + r_i;
        let inner_x1 = x1 - r_i;
        let inner_y0 = y0 + r_i;
        let inner_y1 = y1 - r_i;

        for y in y0..=y1 {
            if y < 0 || y >= self.height as i32 {
                continue;
            }
            let in_vertical_corner = y < inner_y0 || y > inner_y1;
            if !in_vertical_corner {
                // Fast path: flat interior scanline with zero sqrt() calls
                let left = x0.max(0);
                let right = x1.min(self.width as i32 - 1);
                if left <= right {
                    let row_offset = (y as usize) * self.width;
                    for x in left..=right {
                        let col = if let Some(b_col) = border
                            && (x == x0 || x == x1)
                        {
                            b_col
                        } else {
                            fill
                        };
                        let idx = (row_offset + x as usize) * 3;
                        self.pixels[idx] = col.0;
                        self.pixels[idx + 1] = col.1;
                        self.pixels[idx + 2] = col.2;
                    }
                }
                continue;
            }

            // Corner band: flat fill between inner_x0..=inner_x1, sqrt() only in left/right r×r corners
            let mid_left = inner_x0.max(0);
            let mid_right = inner_x1.min(self.width as i32 - 1);
            if mid_left <= mid_right {
                let row_offset = (y as usize) * self.width;
                let col = if let Some(b_col) = border
                    && (y == y0 || y == y1)
                {
                    b_col
                } else {
                    fill
                };
                for x in mid_left..=mid_right {
                    let idx = (row_offset + x as usize) * 3;
                    self.pixels[idx] = col.0;
                    self.pixels[idx + 1] = col.1;
                    self.pixels[idx + 2] = col.2;
                }
            }

            let dy = if y < inner_y0 {
                (inner_y0 - y) as f32
            } else {
                (y - inner_y1) as f32
            };
            for x in (x0..inner_x0).chain((inner_x1 + 1)..=x1) {
                let dx = if x < inner_x0 {
                    (inner_x0 - x) as f32
                } else {
                    (x - inner_x1) as f32
                };
                let dist = (dx * dx + dy * dy).sqrt();
                if r <= 0.0 || dist <= r {
                    if let Some(b_col) = border
                        && dist > r - 1.2
                    {
                        self.blend_pixel(x, y, b_col, 1.0);
                    } else {
                        self.blend_pixel(x, y, fill, 1.0);
                    }
                } else if dist < r + 1.0 {
                    let aa = (r + 1.0 - dist).clamp(0.0, 1.0);
                    self.blend_pixel(x, y, border.unwrap_or(fill), aa);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgb) {
        let min_x = (cx - radius - 1.0).floor() as i32;
        let max_x = (cx + radius + 1.0).ceil() as i32;
        let min_y = (cy - radius - 1.0).floor() as i32;
        let max_y = (cy + radius + 1.0).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
                if d <= radius - 0.5 {
                    self.blend_pixel(x, y, color, 1.0);
                } else if d < radius + 0.5 {
                    self.blend_pixel(x, y, color, (radius + 0.5 - d).clamp(0.0, 1.0));
                }
            }
        }
    }

    fn draw_hline(&mut self, x0: i32, x1: i32, y: i32, color: Rgb, dashed: bool) {
        for x in x0..=x1 {
            if !dashed || ((x - x0) % 10) < 5 {
                self.blend_pixel(x, y, color, 1.0);
            }
        }
    }

    fn draw_vline(&mut self, x: i32, y0: i32, y1: i32, color: Rgb) {
        for y in y0..=y1 {
            self.blend_pixel(x, y, color, 1.0);
        }
    }

    /// Anti-aliased thick line segment using signed distance to segment.
    fn draw_thick_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: Rgb,
    ) {
        let half = thickness * 0.5;
        let pad = half + 1.2;
        let min_x = x0.min(x1).floor() as i32 - pad.ceil() as i32;
        let max_x = x0.max(x1).ceil() as i32 + pad.ceil() as i32;
        let min_y = y0.min(y1).floor() as i32 - pad.ceil() as i32;
        let max_y = y0.max(y1).ceil() as i32 + pad.ceil() as i32;

        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let fx = px as f32;
                let fy = py as f32;
                let t = if len_sq > 1e-6 {
                    (((fx - x0) * dx + (fy - y0) * dy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let proj_x = x0 + t * dx;
                let proj_y = y0 + t * dy;
                let dist = ((fx - proj_x).powi(2) + (fy - proj_y).powi(2)).sqrt();
                if dist <= half - 0.5 {
                    self.blend_pixel(px, py, color, 1.0);
                } else if dist < half + 0.7 {
                    let alpha = ((half + 0.7 - dist) / 1.2).clamp(0.0, 1.0);
                    self.blend_pixel(px, py, color, alpha);
                }
            }
        }
    }

    fn draw_text(&mut self, x: i32, y: i32, text: &str, scale: i32, color: Rgb) {
        let s = scale.max(1);
        let mut cursor_x = x;
        for ch in text.chars() {
            let glyph = glyph_5x7(ch);
            for (row_idx, &row_bits) in glyph.iter().enumerate() {
                for col_idx in 0..5 {
                    if (row_bits & (1 << (4 - col_idx))) != 0 {
                        for sy in 0..s {
                            for sx in 0..s {
                                self.blend_pixel(
                                    cursor_x + col_idx * s + sx,
                                    y + (row_idx as i32) * s + sy,
                                    color,
                                    1.0,
                                );
                            }
                        }
                    }
                }
            }
            cursor_x += 6 * s;
        }
    }

    fn text_width(text: &str, scale: i32) -> i32 {
        let count = text.chars().count() as i32;
        if count == 0 {
            0
        } else {
            (count * 6 - 1) * scale.max(1)
        }
    }

    /// Encodes the RGB buffer into a spec-compliant zlib-compressed PNG byte vector.
    fn encode_png(&self) -> Vec<u8> {
        let row_bytes = self.width * 3;
        // Apply PNG Sub filter (type 1) per scanline for much smaller compressed PNGs
        let mut filtered = Vec::with_capacity((row_bytes + 1) * self.height);
        for y in 0..self.height {
            filtered.push(1u8); // Filter type: Sub
            let row_start = y * row_bytes;
            let row = &self.pixels[row_start..row_start + row_bytes];
            for i in 0..row_bytes {
                let left = if i >= 3 { row[i - 3] } else { 0 };
                filtered.push(row[i].wrapping_sub(left));
            }
        }

        // Fast zlib level 1 cuts WASM CPU compression time ~3-4x while keeping PNGs compact
        let compressed = compress_to_vec_zlib(&filtered, 1);

        let mut png = Vec::with_capacity(64 + compressed.len());
        png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&(self.width as u32).to_be_bytes());
        ihdr[4..8].copy_from_slice(&(self.height as u32).to_be_bytes());
        ihdr[8] = 8; // bit depth
        ihdr[9] = 2; // color type: truecolor RGB
        ihdr[10] = 0; // compression: deflate
        ihdr[11] = 0; // filter: adaptive
        ihdr[12] = 0; // interlace: none
        write_png_chunk(&mut png, b"IHDR", &ihdr);
        write_png_chunk(&mut png, b"IDAT", &compressed);
        write_png_chunk(&mut png, b"IEND", &[]);
        png
    }
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(chunk_type);
    hasher.update(data);
    out.extend_from_slice(&hasher.finalize().to_be_bytes());
}

fn format_dollar_tick(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("${:.1}M", v / 1_000_000.0)
    } else if v >= 100_000.0 {
        format!("${:.0}k", v / 1_000.0)
    } else if v >= 1_000.0 {
        let k = v / 1_000.0;
        if (k - k.round()).abs() < 0.05 {
            format!("${:.0}k", k.round())
        } else {
            format!("${k:.1}k")
        }
    } else {
        format!("${v:.0}")
    }
}

fn compute_nice_ticks(min_v: f64, max_v: f64, scale: ChartScale) -> (f64, f64, Vec<f64>) {
    if !min_v.is_finite() || !max_v.is_finite() || max_v <= min_v {
        return (8_000.0, 12_000.0, vec![8_000.0, 10_000.0, 12_000.0]);
    }
    if scale == ChartScale::Log {
        let lo = min_v.max(1.0);
        let hi = max_v.max(lo * 1.1);
        let lo_ln = lo.ln();
        let hi_ln = hi.ln();
        let pad = (hi_ln - lo_ln) * 0.06;
        let dom_lo = (lo_ln - pad).exp();
        let dom_hi = (hi_ln + pad).exp();
        let mut ticks = Vec::with_capacity(5);
        for i in 0..5 {
            let frac = i as f64 / 4.0;
            ticks.push((dom_lo.ln() + frac * (dom_hi.ln() - dom_lo.ln())).exp());
        }
        return (dom_lo, dom_hi, ticks);
    }

    let range = max_v - min_v;
    let padded_min = (min_v - range * 0.05).max(0.0);
    let padded_max = max_v + range * 0.07;
    let rough_step = (padded_max - padded_min) / 4.0;
    if !rough_step.is_finite() || rough_step <= 1e-9 {
        return (8_000.0, 12_000.0, vec![8_000.0, 10_000.0, 12_000.0]);
    }
    let mag = 10_f64.powf(rough_step.log10().floor());
    let norm = rough_step / mag;
    let nice_step = if norm <= 1.25 {
        1.0 * mag
    } else if norm <= 2.5 {
        2.0 * mag
    } else if norm <= 5.5 {
        5.0 * mag
    } else {
        10.0 * mag
    };

    let dom_lo = (padded_min / nice_step).floor() * nice_step;
    let dom_hi = (padded_max / nice_step).ceil() * nice_step;
    let mut ticks = Vec::new();
    let mut v = dom_lo;
    let mut guard = 0;
    while v <= dom_hi + nice_step * 0.01 && guard < 10 {
        ticks.push(v);
        v += nice_step;
        guard += 1;
    }
    (dom_lo, dom_hi, ticks)
}

/// Renders an 800x420 Open Graph PNG chart card for the supplied aligned equity series.
#[must_use]
pub fn render_og_chart_png(input: &OgChartInput) -> Vec<u8> {
    render_canvas(input).encode_png()
}

const TREND_FULL: Rgb = Rgb::from_hex(0x10b981);
const TREND_HALF: Rgb = Rgb::from_hex(0xeab308);
const TREND_CASH: Rgb = Rgb::from_hex(0xf43f5e);
const PIN_COLOR: Rgb = Rgb::from_hex(0x38bdf8);
/// Matches the interactive chart's `ReferenceArea` fill opacity for trend regimes.
const TREND_BAND_ALPHA: f32 = 0.15;
/// Upper bound on drawn rebalance pins so very active strategies stay legible and cheap.
const MAX_OVERLAY_PINS: usize = 200;

fn trend_color(regime: TrendRegime) -> Rgb {
    match regime {
        TrendRegime::Full => TREND_FULL,
        TrendRegime::Half => TREND_HALF,
        TrendRegime::Cash => TREND_CASH,
    }
}

fn render_canvas(input: &OgChartInput) -> Canvas {
    let mut canvas = Canvas::new(OG_WIDTH as usize, OG_HEIGHT as usize, BG_OUTER);

    // Outer dark fintech card
    canvas.fill_rounded_rect(
        Rect {
            x: 14,
            y: 12,
            w: 772,
            h: 396,
        },
        14,
        CARD_BG,
        Some(CARD_BORDER),
    );

    // Header title + date window + right brand pill
    let title_upper = input.title.to_ascii_uppercase();
    canvas.draw_text(34, 28, &title_upper, 2, TITLE_COLOR);

    let start_label = input.dates.first().map_or("N/A", String::as_str);
    let end_label = input.dates.last().map_or("N/A", String::as_str);
    let scale_label = match input.scale {
        ChartScale::Linear => "Linear",
        ChartScale::Log => "Log",
    };
    let mut subtitle = format!("{start_label} to {end_label}  |  {scale_label}");
    if let Some(label) = &input.strategy_label {
        let short: String = label.chars().take(40).collect();
        subtitle.push_str(&format!("  |  {short}"));
    }
    canvas.draw_text(34, 50, &subtitle, 1, SUBTITLE_COLOR);

    let brand = "PORTFOLIO BACKTESTER";
    let brand_w = Canvas::text_width(brand, 1);
    canvas.fill_rounded_rect(
        Rect {
            x: 766 - brand_w - 20,
            y: 28,
            w: brand_w + 20,
            h: 21,
        },
        6,
        Rgb::from_hex(0x0f1f24),
        Some(Rgb::from_hex(0x134e4a)),
    );
    canvas.draw_text(766 - brand_w - 10, 35, brand, 1, BRAND_ACCENT);

    // Legend row(s) with colored dots + name + CAGR & Sharpe
    let max_legend_x = 766;
    let mut lx = 34;
    let mut ly = 70;
    let mut legend_rows = 1;
    for s in &input.series {
        let short_label: String = if s.label.chars().count() > 24 {
            let t: String = s.label.chars().take(22).collect();
            format!("{t}..")
        } else {
            s.label.clone()
        };
        let cagr_pct = s.cagr * 100.0;
        let sign = if cagr_pct >= 0.0 { "+" } else { "" };
        let entry_text = format!("{short_label} ({sign}{cagr_pct:.1}% / {:.2} SR)", s.sharpe);
        let pill_w = 18 + Canvas::text_width(&entry_text, 1) + 10;
        if lx > 34 && lx + pill_w > max_legend_x && legend_rows < 2 {
            lx = 34;
            ly += 22;
            legend_rows += 1;
        }
        if lx + pill_w <= max_legend_x + 20 {
            canvas.fill_rounded_rect(
                Rect {
                    x: lx,
                    y: ly - 3,
                    w: pill_w,
                    h: 17,
                },
                8,
                Rgb::from_hex(0x0f172a),
                Some(CARD_BORDER),
            );
            canvas.fill_circle((lx + 9) as f32, (ly + 5) as f32, 3.3, s.color);
            canvas.draw_text(lx + 17, ly + 2, &entry_text, 1, LEGEND_TEXT_COLOR);
            lx += pill_w + 8;
        }
    }

    // Plot region
    let plot_left = 86_i32;
    let plot_right = 760_i32;
    let plot_top = if legend_rows > 1 { 122_i32 } else { 102_i32 };
    let plot_bottom = 368_i32;
    let plot_w = (plot_right - plot_left) as f64;
    let plot_h = (plot_bottom - plot_top) as f64;

    // Determine Y range across all series
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for s in &input.series {
        for &v in &s.values {
            if v.is_finite() && v > 0.0 {
                if v < min_v {
                    min_v = v;
                }
                if v > max_v {
                    max_v = v;
                }
            }
        }
    }
    let (dom_lo, dom_hi, y_ticks) = compute_nice_ticks(min_v, max_v, input.scale);

    let map_y = |v: f64| -> f32 {
        let norm = match input.scale {
            ChartScale::Linear => ((v - dom_lo) / (dom_hi - dom_lo).max(1e-9)).clamp(0.0, 1.0),
            ChartScale::Log => {
                let lo = dom_lo.max(1.0).ln();
                let hi = dom_hi.max(dom_lo + 1.0).ln();
                ((v.max(1.0).ln() - lo) / (hi - lo).max(1e-9)).clamp(0.0, 1.0)
            }
        };
        (plot_bottom as f64 - norm * plot_h) as f32
    };

    let n_points = input.dates.len();
    let x_at = |idx: usize| -> i32 {
        plot_left + ((idx as f64 / (n_points.max(2) - 1) as f64) * plot_w).round() as i32
    };
    let overlay_series = input.series.iter().find(|s| s.overlay != OgOverlay::None);

    // Trend allocation shading sits behind gridlines and curves.
    if let Some(series) = overlay_series
        && let OgOverlay::TrendBands(bands) = &series.overlay
    {
        for band in bands {
            let color = trend_color(band.regime);
            for px in x_at(band.start_idx)..=x_at(band.end_idx) {
                for py in plot_top..=plot_bottom {
                    canvas.blend_pixel(px, py, color, TREND_BAND_ALPHA);
                }
            }
        }
    }

    // Gridlines + Y-axis labels
    for &tick in &y_ticks {
        let y = map_y(tick).round() as i32;
        if y >= plot_top - 4 && y <= plot_bottom + 4 {
            canvas.draw_hline(plot_left, plot_right, y, GRID_COLOR, true);
            let lbl = format_dollar_tick(tick);
            let lw = Canvas::text_width(&lbl, 1);
            canvas.draw_text(plot_left - lw - 10, y - 3, &lbl, 1, SUBTITLE_COLOR);
        }
    }

    // X-axis & Y-axis spines
    canvas.draw_hline(plot_left, plot_right, plot_bottom, AXIS_COLOR, false);
    canvas.draw_vline(plot_left, plot_top, plot_bottom, AXIS_COLOR);

    // X-axis date ticks (up to 6 evenly spaced dates)
    let n_dates = input.dates.len();
    if n_dates >= 2 {
        let tick_count = 6usize.min(n_dates);
        for i in 0..tick_count {
            let idx = (i * (n_dates - 1)) / (tick_count - 1);
            let x = plot_left + ((idx as f64 / (n_dates - 1) as f64) * plot_w).round() as i32;
            canvas.draw_vline(x, plot_bottom, plot_bottom + 4, AXIS_COLOR);
            let date_str = input.dates[idx].get(..7).unwrap_or(&input.dates[idx]);
            let tw = Canvas::text_width(date_str, 1);
            let tx = (x - tw / 2).clamp(plot_left, plot_right - tw);
            canvas.draw_text(tx, plot_bottom + 10, date_str, 1, SUBTITLE_COLOR);
        }
    }

    // Subtle vertical gradient fill under the first curve
    if let Some(lead) = input.series.first()
        && lead.values.len() >= 2
    {
        let n = lead.values.len();
        for px in plot_left..=plot_right {
            let frac = (px - plot_left) as f64 / plot_w.max(1.0);
            let fidx = frac * (n - 1) as f64;
            let i0 = (fidx.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let t = fidx - i0 as f64;
            let val = lead.values[i0] * (1.0 - t) + lead.values[i1] * t;
            let y_curve = (map_y(val).round() as i32).clamp(plot_top, plot_bottom);
            let span = (plot_bottom - y_curve).max(1) as f32;
            for py in y_curve..plot_bottom {
                let fade = 1.0 - (py - y_curve) as f32 / span;
                canvas.blend_pixel(px, py, lead.color, 0.14 * fade * fade);
            }
        }
    }

    // Draw curves back-to-front (benchmarks first, custom portfolios on top)
    let mut draw_order: Vec<&OgSeries> = input.series.iter().collect();
    draw_order.sort_by_key(|s| s.is_primary);

    for s in draw_order {
        let n = s.values.len();
        if n < 2 {
            continue;
        }
        // Downsample long series to ~350 segments for fast, smooth rendering
        let stride = if n > 400 { n / 350 } else { 1 };
        let thickness = if s.is_primary { 2.4 } else { 1.8 };
        let mut prev_pt: Option<(f32, f32)> = None;

        for idx in (0..n).step_by(stride).chain(std::iter::once(n - 1)) {
            let val = s.values[idx];
            if !val.is_finite() || val <= 0.0 {
                continue;
            }
            let x = plot_left as f32 + ((idx as f64 / (n - 1) as f64) * plot_w) as f32;
            let y = map_y(val);
            if let Some((px, py)) = prev_pt {
                canvas.draw_thick_segment(px, py, x, y, thickness, s.color);
            }
            prev_pt = Some((x, y));
        }

        if let Some((ex, ey)) = prev_pt {
            canvas.fill_circle(ex, ey, if s.is_primary { 3.6 } else { 2.8 }, s.color);
        }
    }

    // Rebalance pins for the active discrete-strategy filter: dashed line + dot on the curve.
    if let Some(series) = overlay_series
        && let OgOverlay::EventPins(pins) = &series.overlay
    {
        let step = pins.len().div_ceil(MAX_OVERLAY_PINS).max(1);
        for &idx in pins.iter().step_by(step) {
            let Some(&value) = series.values.get(idx) else {
                continue;
            };
            let x = x_at(idx);
            for y in plot_top..=plot_bottom {
                if (y - plot_top) % 7 < 4 {
                    canvas.blend_pixel(x, y, PIN_COLOR, 0.78);
                }
            }
            canvas.fill_circle(x as f32, map_y(value), 3.4, PIN_COLOR);
        }
    }

    canvas
}

/// Runs all custom backtests + built-in benchmarks in `query` against `market_data`, aligns them
/// onto their common date window, and renders an 800x420 Open Graph PNG.
///
/// # Errors
///
/// Returns [`BacktestError`] if no valid series can be aligned with at least 2 trading days.
pub fn build_og_chart(
    query: &ChartQuery,
    market_data: &MarketData,
) -> Result<Vec<u8>, BacktestError> {
    struct PlottedCurve {
        label: String,
        color: Rgb,
        is_primary: bool,
        points: BTreeMap<String, f64>,
        /// Backtest details used to derive the strategy-filter overlay (selected custom only).
        overlay_source: Option<PortfolioResult>,
    }

    let mut curves: Vec<PlottedCurve> = Vec::new();

    let irx_bars = market_data.bars(RISK_FREE_RATE_TICKER);

    for (idx, bt) in query.custom_backtests.iter().enumerate() {
        let full_req = bt.to_full_history_request();
        let rf_schedule = RiskFreeSchedule::from_rate(bt.risk_free_rate, irx_bars);
        if let Ok(resp) = backtest::run_portfolio_backtest(
            &full_req,
            bt.portfolio.clone(),
            rf_schedule,
            market_data,
        ) {
            let is_overlay_target =
                query.strategy_filter.is_some() && idx == query.selected_custom.unwrap_or(0);
            let mut points = BTreeMap::new();
            for pt in &resp.series {
                if pt.value.is_finite() && pt.value > 0.0 {
                    points.insert(pt.date.clone(), pt.value);
                }
            }
            if points.len() >= 2 {
                curves.push(PlottedCurve {
                    label: bt.display_name.clone(),
                    color: CUSTOM_SERIES_PALETTE[idx % CUSTOM_SERIES_PALETTE.len()],
                    is_primary: true,
                    points,
                    overlay_source: is_overlay_target.then_some(resp.portfolio),
                });
            }
        }
    }

    for ticker in &query.built_in_benchmarks {
        if let Some(bars) = market_data.bars(ticker) {
            let mut points = BTreeMap::new();
            for bar in bars {
                if bar.adj_close.is_finite() && bar.adj_close > 0.0 {
                    points.insert(bar.date.clone(), bar.adj_close);
                }
            }
            if points.len() >= 2 {
                curves.push(PlottedCurve {
                    label: benchmark_label(ticker).to_string(),
                    color: benchmark_color(ticker),
                    is_primary: false,
                    points,
                    overlay_source: None,
                });
            }
        }
    }

    if curves.is_empty() {
        return Err(BacktestError::InsufficientData(
            "No valid chart series available to render preview.".to_string(),
        ));
    }

    // Align to the common overlapping date window across all plotted curves
    let mut common_start = curves
        .iter()
        .filter_map(|c| c.points.keys().next().cloned())
        .max()
        .unwrap_or_default();
    let mut common_end = curves
        .iter()
        .filter_map(|c| c.points.keys().next_back().cloned())
        .min()
        .unwrap_or_default();

    if let Some(req_start) = &query.start_date
        && req_start > &common_start
    {
        common_start.clone_from(req_start);
    }
    if let Some(req_end) = &query.end_date
        && req_end < &common_end
    {
        common_end.clone_from(req_end);
    }

    // Master trading dates from the first curve within [common_start, common_end]
    let dates: Vec<String> = curves[0]
        .points
        .keys()
        .filter(|d| d.as_str() >= common_start.as_str() && d.as_str() <= common_end.as_str())
        .filter(|d| curves.iter().all(|c| c.points.contains_key(*d)))
        .cloned()
        .collect();

    if dates.len() < 2 {
        return Err(BacktestError::InsufficientData(
            "Fewer than 2 overlapping trading days across requested chart series.".to_string(),
        ));
    }

    // Build daily historical risk-free rate series from ^IRX (forward-filled, 4.36% fallback)
    let daily_rf_pcts = RiskFreeSchedule::from_rate(RiskFreeRate::Historical, irx_bars)
        .daily_rates_for_dates(&dates);

    let mut og_series = Vec::with_capacity(curves.len());
    for curve in curves {
        let mut raw_vals = Vec::with_capacity(dates.len());
        for d in &dates {
            if let Some(&v) = curve.points.get(d) {
                raw_vals.push(v);
            }
        }
        if raw_vals.len() != dates.len() || raw_vals[0] <= 0.0 {
            continue;
        }
        let scale = 10_000.0 / raw_vals[0];
        let rebased: Vec<f64> = raw_vals.into_iter().map(|v| v * scale).collect();
        let (cagr, sharpe) = backtest::compute_metrics_with_rf(&dates, &rebased, &daily_rf_pcts)
            .map_or((0.0, 0.0), |out| {
                (out.metrics.cagr, out.metrics.sharpe_ratio)
            });

        let overlay = match (&query.strategy_filter, &curve.overlay_source) {
            (Some(filter), Some(portfolio)) => build_overlay(
                filter,
                OverlaySource {
                    strategies: &portfolio.strategies,
                    metadata: &portfolio.strategy_metadata,
                    events: &portfolio.rebalance_events,
                    telemetry: &portfolio.strategy_telemetry,
                },
                &dates,
            ),
            _ => OgOverlay::None,
        };

        og_series.push(OgSeries {
            label: curve.label,
            color: curve.color,
            values: rebased,
            cagr,
            sharpe,
            is_primary: curve.is_primary,
            overlay,
        });
    }

    if og_series.is_empty() {
        return Err(BacktestError::InsufficientData(
            "Unable to rebase chart series for preview.".to_string(),
        ));
    }

    let strategy_label = query
        .strategy_filter
        .clone()
        .filter(|_| og_series.iter().any(|s| s.overlay != OgOverlay::None));

    Ok(render_og_chart_png(&OgChartInput {
        title: "Growth of $10,000".to_string(),
        dates,
        series: og_series,
        scale: query.scale,
        strategy_label,
    }))
}

/// Crisp 5x7 ASCII bitmap font (each byte's low 5 bits represent one row, MSB on the left).
const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        'a' => [
            0b00000, 0b00000, 0b01110, 0b00001, 0b01111, 0b10001, 0b01111,
        ],
        'b' => [
            0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'c' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b10000, 0b10001, 0b01110,
        ],
        'd' => [
            0b00001, 0b00001, 0b01111, 0b10001, 0b10001, 0b10001, 0b01111,
        ],
        'e' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110,
        ],
        'f' => [
            0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000,
        ],
        'g' => [
            0b00000, 0b00000, 0b01111, 0b10001, 0b01111, 0b00001, 0b01110,
        ],
        'h' => [
            0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001,
        ],
        'i' => [
            0b00100, 0b00000, 0b01100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'j' => [
            0b00010, 0b00000, 0b00110, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'k' => [
            0b10000, 0b10000, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010,
        ],
        'l' => [
            0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'm' => [
            0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10001, 0b10001,
        ],
        'n' => [
            0b00000, 0b00000, 0b11110, 0b10001, 0b10001, 0b10001, 0b10001,
        ],
        'o' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'p' => [
            0b00000, 0b00000, 0b11110, 0b10001, 0b11110, 0b10000, 0b10000,
        ],
        'q' => [
            0b00000, 0b00000, 0b01111, 0b10001, 0b01111, 0b00001, 0b00001,
        ],
        'r' => [
            0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000,
        ],
        's' => [
            0b00000, 0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110,
        ],
        't' => [
            0b01000, 0b01000, 0b11100, 0b01000, 0b01000, 0b01001, 0b00110,
        ],
        'u' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101,
        ],
        'v' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'w' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010,
        ],
        'x' => [
            0b00000, 0b00000, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001,
        ],
        'y' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110,
        ],
        'z' => [
            0b00000, 0b00000, 0b11111, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '$' => [
            0b00100, 0b01111, 0b10100, 0b01110, 0b00101, 0b11110, 0b00100,
        ],
        '%' => [
            0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        '-' | '—' | '–' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '±' => [
            0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000, 0b11111,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        ',' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        ':' => [
            0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '(' => [
            0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010,
        ],
        ')' => [
            0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000,
        ],
        '|' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        '&' => [
            0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101,
        ],
        '→' => [
            0b00000, 0b00100, 0b00010, 0b11111, 0b00010, 0b00100, 0b00000,
        ],
        '·' => [
            0b00000, 0b00000, 0b00000, 0b00100, 0b00000, 0b00000, 0b00000,
        ],
        ' ' => [0; 7],
        _ => [
            0b00000, 0b01110, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_800x420_png_for_multi_series_chart() {
        let dates: Vec<String> = (0..60)
            .map(|i| format!("2024-{:02}-{:02}", (i / 20) + 1, (i % 20) + 1))
            .collect();
        let kai: Vec<f64> = (0..60)
            .map(|i| 10_000.0 * (1.0 + 0.002 * i as f64))
            .collect();
        let razor: Vec<f64> = (0..60)
            .map(|i| 10_000.0 * (1.0 + 0.005 * i as f64))
            .collect();
        let spy: Vec<f64> = (0..60)
            .map(|i| 10_000.0 * (1.0 + 0.003 * i as f64))
            .collect();

        let png = render_og_chart_png(&OgChartInput {
            title: "Growth of $10,000".to_string(),
            dates,
            series: vec![
                OgSeries {
                    label: "Razor Sharpe ±3% rebalance".to_string(),
                    color: CUSTOM_SERIES_PALETTE[0],
                    values: razor,
                    cagr: 0.241,
                    sharpe: 1.62,
                    is_primary: true,
                    overlay: OgOverlay::None,
                },
                OgSeries {
                    label: "Kai Wealth ±3% rebalance".to_string(),
                    color: CUSTOM_SERIES_PALETTE[1],
                    values: kai,
                    cagr: 0.104,
                    sharpe: 1.98,
                    is_primary: true,
                    overlay: OgOverlay::None,
                },
                OgSeries {
                    label: "S&P 500".to_string(),
                    color: benchmark_color("SPY"),
                    values: spy,
                    cagr: 0.152,
                    sharpe: 0.94,
                    is_primary: false,
                    overlay: OgOverlay::None,
                },
            ],
            scale: ChartScale::Linear,
            strategy_label: None,
        });

        // PNG signature
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        // IHDR dimensions: 800 x 420
        assert_eq!(&png[12..16], b"IHDR");
        let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((w, h), (OG_WIDTH, OG_HEIGHT));
        // Ends with IEND chunk
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        // Compact compressed size (< 150 KB for an 800x420 dark chart)
        assert!(
            png.len() < 150_000,
            "unexpectedly large PNG: {} bytes",
            png.len()
        );
    }

    #[test]
    fn compute_nice_ticks_handles_degenerate_tiny_ranges_without_nan() {
        let (lo, hi, ticks) = compute_nice_ticks(10_000.0, 10_000.0 + 1e-12, ChartScale::Linear);
        assert!(lo.is_finite() && hi.is_finite() && hi > lo);
        assert!(!ticks.is_empty());
        assert!(ticks.iter().all(|t| t.is_finite()));
    }

    fn flat_input(overlay: OgOverlay) -> OgChartInput {
        let n = 61;
        let dates: Vec<String> = (0..n)
            .map(|i| format!("2024-{:02}-{:02}", i / 28 + 1, i % 28 + 1))
            .collect();
        // Gently rising so the curve stays low-left/high-right, away from the sampled top strip.
        let values: Vec<f64> = (0..n).map(|i| 10_000.0 + 20.0 * i as f64).collect();
        OgChartInput {
            title: "Growth".to_string(),
            dates,
            series: vec![OgSeries {
                label: "Portfolio".to_string(),
                color: CUSTOM_SERIES_PALETTE[0],
                values,
                cagr: 0.1,
                sharpe: 1.0,
                is_primary: true,
                overlay,
            }],
            scale: ChartScale::Linear,
            strategy_label: None,
        }
    }

    // Plot region: x 86..760 (60 intervals), top strip y=108 is inside the plot, above any curve.
    const PROBE_Y: usize = 108;
    const PLOT_LEFT: usize = 86;

    #[test]
    fn trend_bands_tint_the_plot_with_the_regime_color() {
        use crate::og_overlay::TrendBand;
        let plain = render_canvas(&flat_input(OgOverlay::None)).pixel(PLOT_LEFT + 100, PROBE_Y);
        let shaded = |regime| {
            render_canvas(&flat_input(OgOverlay::TrendBands(vec![TrendBand {
                start_idx: 0,
                end_idx: 60,
                regime,
            }])))
            .pixel(PLOT_LEFT + 100, PROBE_Y)
        };

        let (full, half, cash) = (
            shaded(TrendRegime::Full),
            shaded(TrendRegime::Half),
            shaded(TrendRegime::Cash),
        );

        let delta = |c: Rgb| {
            (
                i32::from(c.0) - i32::from(plain.0),
                i32::from(c.1) - i32::from(plain.1),
                i32::from(c.2) - i32::from(plain.2),
            )
        };
        let (fr, fg, _) = delta(full);
        let (hr, hg, _) = delta(half);
        let (cr, cg, _) = delta(cash);

        assert!(
            fg > 0 && fg > fr * 2,
            "full should add mostly green: {plain:?} -> {full:?}"
        );
        assert!(
            hr > 0 && hg > 0 && (hr - hg).abs() < hr,
            "half should add yellow (red+green): {plain:?} -> {half:?}"
        );
        assert!(
            cr > 0 && cr > cg * 2,
            "cash should add mostly red: {plain:?} -> {cash:?}"
        );
    }

    #[test]
    fn trend_bands_only_cover_their_own_date_range() {
        use crate::og_overlay::TrendBand;
        let canvas = render_canvas(&flat_input(OgOverlay::TrendBands(vec![TrendBand {
            start_idx: 0,
            end_idx: 20,
            regime: TrendRegime::Cash,
        }])));
        let plain = render_canvas(&flat_input(OgOverlay::None));

        // idx 10 is inside the band, idx 50 is outside it.
        assert_ne!(
            canvas.pixel(PLOT_LEFT + 224, PROBE_Y),
            plain.pixel(PLOT_LEFT + 224, PROBE_Y)
        );
        assert_eq!(
            canvas.pixel(PLOT_LEFT + 561, PROBE_Y),
            plain.pixel(PLOT_LEFT + 561, PROBE_Y)
        );
    }

    #[test]
    fn event_pins_draw_a_vertical_marker_only_at_the_event_date() {
        let pin_x = PLOT_LEFT + 337; // idx 30 of 60 intervals across 674px
        let with_pin = render_canvas(&flat_input(OgOverlay::EventPins(vec![30])));
        let plain = render_canvas(&flat_input(OgOverlay::None));

        // Dash pattern: rows with (y - plot_top) % 7 < 4 are painted; plot_top = 102.
        assert_ne!(with_pin.pixel(pin_x, 103), plain.pixel(pin_x, 103));
        assert_eq!(
            with_pin.pixel(pin_x + 40, 103),
            plain.pixel(pin_x + 40, 103)
        );
    }

    #[test]
    fn strategy_label_appears_in_the_subtitle_row_only_when_provided() {
        let mut input = flat_input(OgOverlay::None);
        let without = render_canvas(&input).pixels;
        input.strategy_label = Some("Trend 21/126d".to_string());

        assert_ne!(render_canvas(&input).pixels, without);
    }

    #[test]
    fn overlay_png_stays_compact() {
        use crate::og_overlay::TrendBand;
        let png = render_og_chart_png(&flat_input(OgOverlay::TrendBands(vec![
            TrendBand {
                start_idx: 0,
                end_idx: 20,
                regime: TrendRegime::Full,
            },
            TrendBand {
                start_idx: 20,
                end_idx: 40,
                regime: TrendRegime::Half,
            },
            TrendBand {
                start_idx: 40,
                end_idx: 60,
                regime: TrendRegime::Cash,
            },
        ])));

        assert!(
            png.len() < 150_000,
            "unexpectedly large PNG: {} bytes",
            png.len()
        );
    }
}
