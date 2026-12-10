export interface ScreenshotLegendItem {
  label: string;
  color: string;
}

export interface ChartScreenshotOptions {
  title: string;
  subtitle: string;
  legend: ScreenshotLegendItem[];
  filename?: string;
}

export type ScreenshotResult = 'copied' | 'downloaded';

export interface ChartScreenshotDeps {
  renderPng?: (svg: SVGSVGElement, options: ChartScreenshotOptions) => Promise<Blob>;
  clipboardWrite?: (items: ClipboardItem[]) => Promise<void>;
  ClipboardItemCtor?: typeof ClipboardItem;
  downloadBlob?: (blob: Blob, filename: string) => void;
}

const DEFAULT_FILENAME = 'portfolio-backtest-chart.png';
const SVG_NS = 'http://www.w3.org/2000/svg';
const CARD_BG = '#0b1120';
const CARD_BORDER = '#1e293b';
const TITLE_COLOR = '#f1f5f9';
const SUBTITLE_COLOR = '#94a3b8';
const LEGEND_TEXT_COLOR = '#e2e8f0';

export function serializeChartSvg(svg: SVGSVGElement, width: number, height: number): string {
  const clone = svg.cloneNode(true) as SVGSVGElement;
  clone.setAttribute('xmlns', SVG_NS);
  clone.setAttribute('xmlns:xlink', 'http://www.w3.org/1999/xlink');
  clone.setAttribute('width', String(Math.round(width)));
  clone.setAttribute('height', String(Math.round(height)));
  if (!clone.getAttribute('viewBox')) {
    clone.setAttribute('viewBox', `0 0 ${Math.round(width)} ${Math.round(height)}`);
  }

  const styleEl = document.createElementNS(SVG_NS, 'style');
  styleEl.textContent =
    'text { font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; }';
  clone.insertBefore(styleEl, clone.firstChild);

  return new XMLSerializer().serializeToString(clone);
}

function measureSvg(svg: SVGSVGElement): { width: number; height: number } {
  const rect = svg.getBoundingClientRect();
  if (rect.width > 0 && rect.height > 0) {
    return { width: rect.width, height: rect.height };
  }
  const attrW = Number.parseFloat(svg.getAttribute('width') ?? '');
  const attrH = Number.parseFloat(svg.getAttribute('height') ?? '');
  return {
    width: Number.isFinite(attrW) && attrW > 0 ? attrW : 860,
    height: Number.isFinite(attrH) && attrH > 0 ? attrH : 350,
  };
}

export function buildSvgDataUrl(svgMarkup: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svgMarkup)}`;
}

function loadSvgImage(svgMarkup: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('Failed to rasterize chart SVG'));
    img.src = buildSvgDataUrl(svgMarkup);
  });
}

function layoutLegendRows(
  ctx: CanvasRenderingContext2D,
  legend: readonly ScreenshotLegendItem[],
  maxWidth: number
): Array<Array<{ item: ScreenshotLegendItem; width: number }>> {
  if (legend.length === 0) return [];
  ctx.font = '500 12px "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace';
  const rows: Array<Array<{ item: ScreenshotLegendItem; width: number }>> = [];
  let currentRow: Array<{ item: ScreenshotLegendItem; width: number }> = [];
  let currentWidth = 0;
  const itemGap = 16;

  for (const item of legend) {
    const textWidth = ctx.measureText(item.label).width;
    const itemWidth = 14 + textWidth; // 8px dot + 6px gap + text
    if (currentRow.length > 0 && currentWidth + itemGap + itemWidth > maxWidth) {
      rows.push(currentRow);
      currentRow = [{ item, width: itemWidth }];
      currentWidth = itemWidth;
    } else {
      currentRow.push({ item, width: itemWidth });
      currentWidth += (currentRow.length > 1 ? itemGap : 0) + itemWidth;
    }
  }
  if (currentRow.length > 0) {
    rows.push(currentRow);
  }
  return rows;
}

export async function renderChartToPngBlob(
  svg: SVGSVGElement,
  options: ChartScreenshotOptions
): Promise<Blob> {
  const { width: svgWidth, height: svgHeight } = measureSvg(svg);
  const svgMarkup = serializeChartSvg(svg, svgWidth, svgHeight);
  const img = await loadSvgImage(svgMarkup);

  const padding = 24;
  const headerHeight = 44;
  const contentWidth = Math.max(Math.round(svgWidth), 480);

  const measureCanvas = document.createElement('canvas');
  const measureCtx = measureCanvas.getContext('2d');
  const legendRows = measureCtx ? layoutLegendRows(measureCtx, options.legend, contentWidth) : [];
  const legendRowHeight = 20;
  const legendHeight = legendRows.length > 0 ? legendRows.length * legendRowHeight + 10 : 0;

  const totalWidth = contentWidth + padding * 2;
  const totalHeight = Math.round(padding + headerHeight + legendHeight + svgHeight + padding);
  const scale = Math.min(Math.max(window.devicePixelRatio || 2, 2), 3);

  const canvas = document.createElement('canvas');
  canvas.width = Math.round(totalWidth * scale);
  canvas.height = Math.round(totalHeight * scale);
  const ctx = canvas.getContext('2d');
  if (!ctx) {
    throw new Error('Canvas 2D context is unavailable');
  }
  ctx.scale(scale, scale);

  // Dark card background + subtle border
  ctx.fillStyle = CARD_BG;
  ctx.fillRect(0, 0, totalWidth, totalHeight);
  ctx.strokeStyle = CARD_BORDER;
  ctx.lineWidth = 1;
  ctx.strokeRect(0.5, 0.5, totalWidth - 1, totalHeight - 1);

  // Header
  ctx.fillStyle = TITLE_COLOR;
  ctx.font = '600 15px ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, sans-serif';
  ctx.textBaseline = 'top';
  ctx.fillText(options.title.toUpperCase(), padding, padding);

  ctx.fillStyle = SUBTITLE_COLOR;
  ctx.font = '400 12px ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, sans-serif';
  ctx.fillText(options.subtitle, padding, padding + 22);

  // Visible series legend
  let y = padding + headerHeight;
  if (legendRows.length > 0) {
    ctx.font = '500 12px "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace';
    ctx.textBaseline = 'middle';
    for (const row of legendRows) {
      let x = padding;
      const rowMidY = y + 8;
      for (const entry of row) {
        ctx.fillStyle = entry.item.color;
        ctx.beginPath();
        ctx.arc(x + 4, rowMidY, 4, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = LEGEND_TEXT_COLOR;
        ctx.fillText(entry.item.label, x + 14, rowMidY);
        x += entry.width + 16;
      }
      y += legendRowHeight;
    }
    y += 10;
  }

  // Draw the Recharts SVG (axes, ticks, grid lines, curves)
  ctx.drawImage(img, padding, y, svgWidth, svgHeight);

  return new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) {
        resolve(blob);
      } else {
        reject(new Error('Failed to encode chart PNG'));
      }
    }, 'image/png');
  });
}

function defaultDownloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function findChartSvg(container: HTMLElement): SVGSVGElement | null {
  const surfaces = Array.from(container.querySelectorAll<SVGSVGElement>('svg.recharts-surface'));
  const candidates =
    surfaces.length > 0 ? surfaces : Array.from(container.querySelectorAll<SVGSVGElement>('svg'));
  if (candidates.length === 0) return null;

  return candidates.reduce((largest, current) => {
    const largestSize = measureSvg(largest);
    const currentSize = measureSvg(current);
    return currentSize.width * currentSize.height > largestSize.width * largestSize.height
      ? current
      : largest;
  });
}

export async function copyChartScreenshot(
  container: HTMLElement,
  options: ChartScreenshotOptions,
  deps: ChartScreenshotDeps = {}
): Promise<ScreenshotResult> {
  const svg = findChartSvg(container);
  if (!svg) {
    throw new Error('Chart SVG element not found');
  }

  const renderPng = deps.renderPng ?? renderChartToPngBlob;
  const clipboardWrite =
    deps.clipboardWrite ??
    (typeof navigator !== 'undefined' && navigator.clipboard?.write
      ? (items: ClipboardItem[]) => navigator.clipboard.write(items)
      : undefined);
  const ClipboardItemCtor =
    deps.ClipboardItemCtor ?? (typeof ClipboardItem !== 'undefined' ? ClipboardItem : undefined);
  const downloadBlob = deps.downloadBlob ?? defaultDownloadBlob;
  const filename = options.filename ?? DEFAULT_FILENAME;

  // Start rendering immediately while keeping the Promise for Safari's user-gesture ClipboardItem requirement
  const blobPromise = renderPng(svg, options);

  let promiseClipboardFailed = false;
  if (clipboardWrite && ClipboardItemCtor) {
    try {
      await clipboardWrite([new ClipboardItemCtor({ 'image/png': blobPromise })]);
      return 'copied';
    } catch {
      promiseClipboardFailed = true;
    }
  }

  const blob = await blobPromise;

  // Retry with the resolved Blob for browsers/webviews whose ClipboardItem rejects Promise values
  if (clipboardWrite && ClipboardItemCtor && promiseClipboardFailed) {
    try {
      await clipboardWrite([new ClipboardItemCtor({ 'image/png': blob })]);
      return 'copied';
    } catch {
      // Fall through to PNG download if clipboard write is blocked or unsupported
    }
  }

  downloadBlob(blob, filename);
  return 'downloaded';
}
