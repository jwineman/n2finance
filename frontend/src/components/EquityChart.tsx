import { EquityChartCanvas } from './equity-chart/EquityChartCanvas';
import {
  EquityChartRoot,
  type ChartDateRangeValue,
  type ChartStrategyFilter,
  type DcaChartMode,
  type EquityChartProps,
} from './equity-chart/EquityChartContext';
import { EquityChartDateRangeBar } from './equity-chart/EquityChartDateRangeBar';
import { EquityChartOverlayBar } from './equity-chart/EquityChartOverlayBar';
import { EquityChartScreenshotToast } from './equity-chart/EquityChartScreenshotToast';
import { EquityChartSeriesPills } from './equity-chart/EquityChartSeriesPills';
import { EquityChartToolbar } from './equity-chart/EquityChartToolbar';

export type { ChartDateRangeValue, ChartStrategyFilter, DcaChartMode, EquityChartProps };

function EquityChartBase({ children, ...props }: EquityChartProps) {
  return (
    <EquityChartRoot {...props}>
      <EquityChartToolbar />
      <EquityChartSeriesPills />
      <EquityChartDateRangeBar />
      <EquityChartOverlayBar />
      <EquityChartCanvas />
      {children}
      <EquityChartScreenshotToast />
    </EquityChartRoot>
  );
}

/**
 * Compound EquityChart component:
 * - Default usage `<EquityChart {...props}>{children}</EquityChart>` composes all standard chart regions.
 * - Custom layouts can compose `<EquityChart.Root>`, `<EquityChart.Toolbar>`, `<EquityChart.SeriesPills>`,
 *   `<EquityChart.DateRangeBar>`, `<EquityChart.OverlayBar>`, `<EquityChart.Canvas>`, and `<EquityChart.ScreenshotToast>`.
 */
export const EquityChart = Object.assign(EquityChartBase, {
  Root: EquityChartRoot,
  Toolbar: EquityChartToolbar,
  SeriesPills: EquityChartSeriesPills,
  DateRangeBar: EquityChartDateRangeBar,
  OverlayBar: EquityChartOverlayBar,
  Canvas: EquityChartCanvas,
  ScreenshotToast: EquityChartScreenshotToast,
});
