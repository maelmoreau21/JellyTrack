<script lang="ts">
  // When and how people watch over the selected period, above the detailed analysis.
  import Chart from '../Chart.svelte';
  import ChartCard from './ChartCard.svelte';
  import HourCharts from './HourCharts.svelte';
  import { useDashboard } from './context';
  import { overviewCharts } from './overview-charts';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData } = $props();

  const context = useDashboard();
  const { app, t, view } = context;
  const charts = $derived(overviewCharts(context, data));
</script>

<HourCharts {charts} />
<div class="dash-grid-2">
  <div class="chart-card u-col-span-1 u-minw-0">
    <div class="card-header">
      <div class="card-title-group">
        <div class="u-flex u-justify-space-between u-items-center u-gap-0_5 u-wrap-wrap">
          <div class="card-title">{t('dashboard.monthlyTime')}</div>
          <div class="u-flex u-items-center u-gap-0_4">
            <button class="btn btn-secondary btn-sm" id="btn-monthly-prev-year" aria-label={t('dashboard.previousYear')} onclick={() => view.monthlyYear--}>◀</button>
            <span class="app-chip font-bold" id="monthly-current-year">{view.monthlyYear}</span>
            <button class="btn btn-secondary btn-sm" id="btn-monthly-next-year" aria-label={t('dashboard.nextYear')} onclick={() => view.monthlyYear++}>▶</button>
          </div>
        </div>
        <div class="card-subtitle">{t('dashboard.monthlyTimeDesc')}</div>
      </div>
    </div>
    <div class="chart-wrap u-h-260px">
      <Chart {app} id="chart-monthly-watch" draw={charts.months} />
    </div>
  </div>
  <ChartCard id="chart-category-pie" title={t('dashboard.categoryBreakdown')} subtitle={t('dashboard.categoryBreakdownDesc')} height={260} draw={charts.categories} />
  <ChartCard id="chart-completion-ratio" title={t('dashboard.completionRate')} subtitle={t('dashboard.completionRateDesc')} height={260} draw={charts.completion} />
  <ChartCard id="chart-client-category" title={t('dashboard.clientFamilies')} subtitle={t('dashboard.clientFamiliesDesc')} height={260} draw={charts.clientFamilies} />
</div>
<ChartCard id="chart-server-load" title={t('dashboard.serverLoad')} subtitle={t('dashboard.serverLoadDesc')} height={280} draw={charts.serverLoad} />
