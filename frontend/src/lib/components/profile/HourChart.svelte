<script lang="ts">
  // Playbacks by hour. A bar opens its details, compared with the average hour.
  import type { App } from '../../runtime/app';
  import { highlightPeak } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import { axisColor, barConfig, baseOptions, describeChart, drawChart, highest, type ChartAxis, type ChartHit } from './profile-charts';
  import type { HourCount } from './types';

  let { app, hours }: { app: App; hours: HourCount[] } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const clock = (item: HourCount) => String(item.hour).padStart(2, '0') + ':00';
  const labels = $derived(hours.map(clock));
  const values = $derived(hours.map(item => item.count));
  const maximum = $derived(highest(values));
  const average = $derived(hours.length ? Math.round(values.reduce((sum, value) => sum + (Number(value) || 0), 0) / hours.length) : 0);

  /** Last hour chosen. It is kept while the panel is closed. */
  let selected = $state.raw<HourCount | null>(null);
  let open = $state(false);
  const difference = $derived(Number(selected?.count) - average);

  function choose(hits: ChartHit[]) {
    const item = hits[0] && hours[hits[0].index];
    if (!item) return;
    open = !(open && selected?.hour === item.hour);
    if (open) selected = item;
  }

  function draw(charts: App['ChartHelper'], id: string) {
    const options = baseOptions();
    const { x, y } = options.scales;
    y.ticks.maxTicksLimit = 6;
    y.border.dash = [3, 7];
    x.ticks.maxRotation = 0;
    x.ticks.autoSkip = false;
    x.ticks.callback = function (this: ChartAxis, value: number, index: number) { return index % 4 === 0 || index === hours.length - 1 ? this.getLabelForValue(value) : ''; };
    options.plugins.tooltip.filter = (context: { datasetIndex: number }) => context.datasetIndex === 0;
    options.onClick = (_event: unknown, hits: ChartHit[]) => choose(hits);
    const config = barConfig(t('playback.plays'), labels, values, highlightPeak(values), options);
    const averageLine = { type: 'line', label: t('charts.average'), data: hours.map(() => average), borderColor: axisColor(), borderWidth: 1, borderDash: [3, 4], pointRadius: 0, order: -1 };
    drawChart(charts, id, average > 0 ? { ...config, data: { labels, datasets: [...config.data.datasets, averageLine] } } : config);
  }
</script>

<div id="profile-hour-selection" data-hour={selected ? selected.hour : undefined} hidden={!open}>
  {#if selected}
    <span>{clock(selected)} · {app.I18n.tn('count.plays', selected.count)}</span>
    <span>({difference > 0 ? '+' : ''}{difference} {t('charts.vsAverage')})</span>
    <a href="/logs?hour={Number(selected.hour)}" data-link>{t('charts.viewLogs')} ↗</a>
    <button type="button" aria-label={t('common.close')} onclick={() => { open = false; }}>×</button>
  {/if}
</div>
<div class="profile-chart profile-hour"><Chart {app} id="profile-hour-chart" role="img" aria-label={describeChart(labels, values)} {draw} /></div>
