<script lang="ts" module>
  export interface Series { label: string; color: string; data: number[] }
</script>

<script lang="ts">
  import type { App } from '../../runtime/app';
  import Chart from '../Chart.svelte';

  let { app, id, labels, series, wholeNumbers = false }: {
    app: App;
    id: string;
    labels: string[];
    series: Series[];
    wholeNumbers?: boolean;
  } = $props();

  type ChartConstructor = new (canvas: HTMLElement, config: object) => { destroy(): void };

  function draw(charts: App['ChartHelper'], canvasId: string) {
    const { Chart: ChartJs } = window as unknown as { Chart?: ChartConstructor };
    charts.destroy(canvasId);
    if (!ChartJs) return;
    (charts.instances as Record<string, unknown>)[canvasId] = new ChartJs(document.getElementById(canvasId)!, {
      type: 'line',
      data: {
        labels,
        datasets: series.map(({ label, color, data }) => ({
          label,
          data,
          borderColor: color,
          backgroundColor: color + '29',
          fill: true,
          tension: 0.35,
          pointRadius: 0,
        })),
      },
      options: {
        responsive: true,
        maintainAspectRatio: false,
        interaction: { mode: 'index', intersect: false },
        scales: { y: { beginAtZero: true, ...(wholeNumbers ? { ticks: { precision: 0 } } : {}) } },
        plugins: { legend: { position: 'bottom' } },
      },
    });
  }
</script>

<div class="ar-chart"><Chart {app} {id} {draw} /></div>
