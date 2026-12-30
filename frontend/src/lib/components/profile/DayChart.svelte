<script lang="ts">
  // Playbacks by day of the week, the busiest one highlighted.
  import type { App } from '../../runtime/app';
  import { highlightPeak } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import { barConfig, baseOptions, describeChart, drawChart, highest } from './profile-charts';
  import type { DayCount } from './types';

  let { app, days }: { app: App; days: DayCount[] } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const dayNames = t('userProfile.dayNames').split(',');
  const labels = $derived(days.map(item => dayNames[item.day] || item.day));
  const values = $derived(days.map(item => item.count));
  const maximum = $derived(highest(values));

  function draw(charts: App['ChartHelper'], id: string) {
    const options = baseOptions();
    options.scales.y.ticks.maxTicksLimit = 6;
    drawChart(charts, id, barConfig(t('playback.plays'), labels, values, highlightPeak(values), options));
  }
</script>

<div class="profile-chart profile-day">
  {#if maximum > 0}
    <Chart {app} id="profile-day-chart" role="img" aria-label={describeChart(labels, values)} {draw} />
  {:else}
    <div class="profile-empty">{t('common.noData')}</div>
  {/if}
</div>
