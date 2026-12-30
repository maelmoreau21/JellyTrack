<script lang="ts">
  // Hours watched on each of the last thirty days.
  import type { App } from '../../runtime/app';
  import { series } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import { barConfig, baseOptions, describeChart, drawChart, type ChartAxis } from './profile-charts';
  import type { DailyHours } from './types';

  let { app, activity }: { app: App; activity: DailyHours[] } = $props();

  const labels = $derived(activity.map(item => item.date));
  const values = $derived(activity.map(item => item.hours));
  const { formatHours } = $derived(app.Utils);

  function draw(charts: App['ChartHelper'], id: string) {
    const options = baseOptions();
    const { x, y } = options.scales;
    // Whole hours: Chart.js picks round steps for the axis.
    y.ticks = { color: x.ticks.color, font: { size: 12 }, precision: 0, maxTicksLimit: 6, callback: (value: number) => formatHours(value) };
    x.ticks.font.size = 12;
    x.ticks.maxRotation = 0;
    x.ticks.callback = function (this: ChartAxis, value: number, index: number) { return index % 5 === 0 ? this.getLabelForValue(value) : ''; };
    options.layout = { padding: { left: 16, right: 10, top: 10, bottom: 0 } };
    options.plugins.tooltip.callbacks = { label: (context: { parsed: { y: number } }) => formatHours(context.parsed.y) };
    drawChart(charts, id, barConfig(String(app.I18n.t('playback.plays')), labels, values, series(0), options));
  }
</script>

<div class="profile-chart profile-activity"><Chart {app} id="profile-activity-chart" role="img" aria-label={describeChart(labels, values.map(formatHours))} {draw} /></div>
