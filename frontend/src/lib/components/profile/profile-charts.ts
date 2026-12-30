// Chart.js settings of the profile page.
import type { App } from '../../runtime/app';

export interface ChartInstance {
  ctx: CanvasRenderingContext2D;
  data: { labels: string[]; datasets: { data: number[] }[] };
  update(): void;
  getDataVisibility(index: number): boolean;
  toggleDataVisibility(index: number): void;
  getActiveElements(): { index: number; element: { x: number; y: number } }[];
}
export interface ChartHit { index: number }
/** `this` of an axis callback. */
export interface ChartAxis { getLabelForValue(value: number): string }
type ChartConstructor = new (canvas: HTMLElement | null, config: unknown) => ChartInstance;

export const themeColor = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
export const axisColor = () => themeColor('--muted-foreground') || '#94a3b8';

/** Draws a chart and hands it to the shared helper, which destroys it with the page. */
export function drawChart(charts: App['ChartHelper'], id: string, config: unknown): ChartInstance {
  const { Chart } = window as unknown as { Chart: ChartConstructor };
  charts.destroy(id);
  const chart = new Chart(document.getElementById(id), config);
  (charts.instances as Record<string, ChartInstance>)[id] = chart;
  return chart;
}

export interface ChartOptions { scales?: any; plugins: any; [option: string]: any }

export function baseOptions(): ChartOptions {
  const axis = axisColor();
  const foreground = themeColor('--foreground');
  const border = themeColor('--border');
  return {
    responsive: true,
    maintainAspectRatio: false,
    animation: false,
    plugins: {
      legend: { display: false },
      tooltip: {
        backgroundColor: themeColor('--surface-raised') || '#0f172a', titleColor: foreground, bodyColor: foreground,
        borderColor: border, borderWidth: 1, cornerRadius: 12,
      },
    },
    scales: {
      x: { grid: { display: false }, border: { display: false }, ticks: { color: axis, font: { size: 11 } } },
      y: { beginAtZero: true, border: { display: false, dash: [3, 3] }, grid: { color: border }, ticks: { color: axis, precision: 0, font: { size: 10 } } },
    },
  };
}

export function barConfig(label: string, labels: (string | number)[], values: number[], color: string | string[], options: ChartOptions) {
  return {
    type: 'bar',
    data: { labels, datasets: [{ label, data: values, backgroundColor: color, borderRadius: 4, maxBarThickness: 48 }] },
    options,
  };
}

/** Text alternative of a chart: every label with its value. */
export function describeChart(labels: (string | number)[], values: unknown[]): string {
  return labels.map((label, index) => label + ': ' + values[index]).join('; ');
}

/** Highest count of a series, never below zero. */
export function highest(values: unknown[]): number {
  return Math.max(0, ...values.map(value => Number(value) || 0));
}
