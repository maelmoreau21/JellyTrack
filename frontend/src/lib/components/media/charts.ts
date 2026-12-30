// Charts with settings of their own, registered with the shared helper so that it can destroy them.
import type { App } from '../../runtime/app';
import { series } from '../../runtime/palette';

export type ChartHelper = App['ChartHelper'];

/** The part of a Chart.js instance these pages change after drawing. */
export interface ChartInstance {
  data: { datasets: { backgroundColor?: string }[] };
  options: any;
  update(mode?: string): void;
}
type ChartConstructor = new (canvas: HTMLElement, config: object) => ChartInstance;

const chartLibrary = () => (window as unknown as { Chart?: ChartConstructor }).Chart;

export function createChart(charts: ChartHelper, id: string, config: object): ChartInstance | undefined {
  const canvas = document.getElementById(id);
  const Chart = chartLibrary();
  if (!canvas || !Chart) return undefined;
  charts.destroy(id);
  const chart = new Chart(canvas, config);
  (charts.instances as Record<string, ChartInstance>)[id] = chart;
  return chart;
}

export function genreChartConfig(charts: ChartHelper, rows: { name: string; count?: number | null }[], label: string, onselect: (genre: string) => void) {
  const theme = charts.getThemeColors();
  const font = { size: 10 };
  return {
    type: 'bar',
    data: {
      labels: rows.map(row => row.name),
      datasets: [{
        label,
        data: rows.map(row => Number(row.count || 0)),
        backgroundColor: series(0),
        barThickness: 20,
        borderRadius: { topRight: 4, bottomRight: 4 },
        borderSkipped: 'start',
      }],
    },
    options: {
      indexAxis: 'y',
      responsive: true,
      maintainAspectRatio: false,
      layout: { padding: { top: 0, right: 30, left: 40, bottom: 0 } },
      plugins: {
        legend: { display: false },
        tooltip: {
          backgroundColor: theme.tooltipBg,
          titleColor: theme.tooltipTitle,
          bodyColor: theme.tooltipText,
          borderColor: theme.tooltipBorder,
          borderWidth: 1,
          padding: 10,
          displayColors: false,
        },
      },
      scales: {
        x: {
          beginAtZero: true,
          border: { display: false, dash: [3, 3] },
          grid: { color: theme.grid, drawTicks: false },
          ticks: { color: theme.text, font, precision: 0 },
        },
        y: {
          border: { display: false },
          grid: { display: false, drawTicks: false },
          ticks: { color: theme.text, font },
        },
      },
      onClick: (_event: unknown, elements: { index: number }[]) => {
        if (elements.length) onselect(rows[elements[0]!.index]!.name);
      },
    },
  };
}

/** Repaints the genre chart in the colours of the current theme. */
export function recolorGenreChart(charts: ChartHelper, chart: ChartInstance) {
  const theme = charts.getThemeColors();
  const { scales, plugins } = chart.options;
  chart.data.datasets[0]!.backgroundColor = series(0);
  scales.x.ticks.color = theme.text;
  scales.y.ticks.color = theme.text;
  scales.x.grid.color = theme.grid;
  plugins.tooltip.backgroundColor = theme.tooltipBg;
  plugins.tooltip.titleColor = theme.tooltipTitle;
  plugins.tooltip.bodyColor = theme.tooltipText;
  plugins.tooltip.borderColor = theme.tooltipBorder;
  chart.update('none');
}
