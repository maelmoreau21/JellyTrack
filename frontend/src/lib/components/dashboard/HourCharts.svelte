<script lang="ts">
  // Activity by hour and by weekday. A click on an hour compares it with the average.
  import ChartCard from './ChartCard.svelte';
  import { useDashboard } from './context';
  import type { overviewCharts } from './overview-charts';

  let { charts }: { charts: ReturnType<typeof overviewCharts> } = $props();

  const { app, t, view } = useDashboard();
  let picked = $state.raw<{ hour: string; count: number; average: number; logs: string }>();
  // Once closed, the comparison stays hidden until the next refresh.
  let closed = $state(false);

  const difference = $derived(picked ? picked.count - picked.average : 0);
  const drawHours = $derived(charts.hours((hour, count, average) => {
    picked = { hour, count, average, logs: view.historyURL({ hour: hour.split(':')[0] ?? '' }) };
  }));
</script>

{#snippet comparison()}
  <div class="u-p-0-1_25-0_5" id="chart-hourly-active-banner" hidden={!picked} style:display={closed ? 'none' : undefined}>
    {#if picked}
      <div class="active-hour-banner">
        <div class="u-flex u-items-center u-gap-0_5 u-wrap-wrap">
          <span class="u-fw-700 u-c-22d3ee">{picked.hour}</span>
          <span>{app.I18n.tn('count.plays', picked.count)}</span>
          <span class="u-muted u-fs-0_75">({difference >= 0 ? '+' : ''}{difference} {t('charts.vsAverage')} {picked.average})</span>
        </div>
        <div class="u-flex u-items-center u-gap-0_5 u-ml-auto">
          <a href={picked.logs} data-link class="btn btn-secondary btn-sm u-p-0_2-0_6 u-fs-0_75 u-decoration-none">{t('charts.viewLogs')} ↗</a>
          <button type="button" class="btn btn-secondary btn-sm u-p-0_15-0_45 u-fs-0_75" data-dismiss="chart-hourly-active-banner" aria-label={t('ui.close')} onclick={() => { closed = true; }}>×</button>
        </div>
      </div>
    {/if}
  </div>
{/snippet}

<div class="dash-grid-2">
  <ChartCard id="chart-activity-by-hour" title={t('dashboard.hourlyActivity')} subtitle={t('dashboard.hourlyActivityDesc')} height={260} draw={drawHours} banner={comparison} />
  <ChartCard id="chart-day-of-week" title={t('dashboard.dayOfWeekActivity')} subtitle={t('dashboard.dayOfWeekActivityDesc')} height={260} draw={charts.weekdays} />
</div>
