import { describe, expect, it, vi } from 'vitest';
import {
  buildSvgDataUrl,
  copyChartScreenshot,
  serializeChartSvg,
  type ChartScreenshotOptions,
} from './chartScreenshot';

function makeSampleSvg(): SVGSVGElement {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('class', 'recharts-surface');
  svg.setAttribute('width', '800');
  svg.setAttribute('height', '350');

  const axisText = document.createElementNS('http://www.w3.org/2000/svg', 'text');
  axisText.textContent = '$10.0k';
  svg.appendChild(axisText);

  const line = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  line.setAttribute('d', 'M0,100 L800,20');
  line.setAttribute('stroke', '#10b981');
  svg.appendChild(line);

  return svg;
}

describe('chartScreenshot', () => {
  it('serializes the chart SVG with xmlns, dimensions, and axis elements without mutating the DOM node', () => {
    const svg = makeSampleSvg();
    const serialized = serializeChartSvg(svg, 800, 350);

    expect(serialized).toContain('xmlns="http://www.w3.org/2000/svg"');
    expect(serialized).toContain('width="800"');
    expect(serialized).toContain('height="350"');
    expect(serialized).toContain('$10.0k');
    expect(serialized).toContain('M0,100 L800,20');
    expect(serialized).toContain('<style>');

    // Original DOM SVG must not have an injected style tag
    expect(svg.querySelector('style')).toBeNull();
  });

  it('writes a PNG ClipboardItem to navigator.clipboard and returns copied', async () => {
    const container = document.createElement('div');
    container.appendChild(makeSampleSvg());

    const fakeBlob = new Blob(['png-bytes'], { type: 'image/png' });
    const renderPng = vi.fn().mockResolvedValue(fakeBlob);
    const write = vi.fn().mockResolvedValue(undefined);

    class FakeClipboardItem {
      readonly items: Record<string, Blob | PromiseLike<Blob>>;
      constructor(items: Record<string, Blob | PromiseLike<Blob>>) {
        this.items = items;
      }
    }

    const opts: ChartScreenshotOptions = {
      title: 'Growth of $10,000',
      subtitle: '2022-02-22 → 2026-12-07 · Linear',
      legend: [{ label: 'Global Stock Market', color: '#60a5fa' }],
    };

    const result = await copyChartScreenshot(container, opts, {
      renderPng,
      clipboardWrite: write,
      ClipboardItemCtor: FakeClipboardItem as unknown as typeof ClipboardItem,
    });

    expect(result).toBe('copied');
    expect(renderPng).toHaveBeenCalledTimes(1);
    expect(write).toHaveBeenCalledTimes(1);
    const passedItems = write.mock.calls[0][0] as FakeClipboardItem[];
    expect(passedItems).toHaveLength(1);
    expect(await passedItems[0].items['image/png']).toBe(fakeBlob);
  });

  it('falls back to downloading a PNG when clipboard image write fails', async () => {
    const container = document.createElement('div');
    container.appendChild(makeSampleSvg());

    const fakeBlob = new Blob(['png-bytes'], { type: 'image/png' });
    const renderPng = vi.fn().mockResolvedValue(fakeBlob);
    const write = vi.fn().mockRejectedValue(new Error('NotAllowedError'));
    const download = vi.fn();

    const result = await copyChartScreenshot(
      container,
      {
        title: 'Growth of $10,000',
        subtitle: '2022-02-22 → 2026-12-07',
        legend: [],
      },
      {
        renderPng,
        clipboardWrite: write,
        downloadBlob: download,
      }
    );

    expect(result).toBe('downloaded');
    expect(download).toHaveBeenCalledWith(fakeBlob, 'portfolio-backtest-chart.png');
  });

  it('encodes serialized SVG as a CSP-safe data URL rather than a blob URL', () => {
    const svg = makeSampleSvg();
    const markup = serializeChartSvg(svg, 800, 350);
    const dataUrl = buildSvgDataUrl(markup);

    expect(dataUrl.startsWith('data:image/svg+xml;charset=utf-8,')).toBe(true);
    // Hex color hashes must be percent-encoded so they do not truncate the data URL
    expect(dataUrl).not.toContain('#10b981');
    expect(dataUrl).toContain('%2310b981');
    expect(decodeURIComponent(dataUrl.slice('data:image/svg+xml;charset=utf-8,'.length))).toBe(
      markup
    );
  });

  it('picks the largest chart surface SVG rather than smaller icon SVGs', async () => {
    const container = document.createElement('div');
    const tinyIcon = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    tinyIcon.setAttribute('class', 'recharts-surface');
    tinyIcon.setAttribute('width', '14');
    tinyIcon.setAttribute('height', '14');
    container.appendChild(tinyIcon);

    const chartSvg = makeSampleSvg();
    container.appendChild(chartSvg);

    const fakeBlob = new Blob(['png-bytes'], { type: 'image/png' });
    const renderPng = vi.fn().mockResolvedValue(fakeBlob);
    const download = vi.fn();

    await copyChartScreenshot(
      container,
      { title: 'Growth of $10,000', subtitle: 'Linear', legend: [] },
      { renderPng, downloadBlob: download }
    );

    expect(renderPng).toHaveBeenCalledWith(chartSvg, expect.any(Object));
  });

  it('retries ClipboardItem with a resolved Blob when Promise-based ClipboardItem is unsupported', async () => {
    const container = document.createElement('div');
    container.appendChild(makeSampleSvg());

    const fakeBlob = new Blob(['png-bytes'], { type: 'image/png' });
    const renderPng = vi.fn().mockResolvedValue(fakeBlob);
    const write = vi.fn().mockResolvedValue(undefined);
    const download = vi.fn();

    class BlobOnlyClipboardItem {
      readonly items: Record<string, Blob>;
      constructor(items: Record<string, Blob | PromiseLike<Blob>>) {
        if (!(items['image/png'] instanceof Blob)) {
          throw new TypeError('Promise values not supported in ClipboardItem');
        }
        this.items = { 'image/png': items['image/png'] };
      }
    }

    const result = await copyChartScreenshot(
      container,
      { title: 'Growth of $10,000', subtitle: 'Linear', legend: [] },
      {
        renderPng,
        clipboardWrite: write,
        ClipboardItemCtor: BlobOnlyClipboardItem as unknown as typeof ClipboardItem,
        downloadBlob: download,
      }
    );

    expect(result).toBe('copied');
    expect(write).toHaveBeenCalledTimes(1);
    expect(download).not.toHaveBeenCalled();
  });
});
