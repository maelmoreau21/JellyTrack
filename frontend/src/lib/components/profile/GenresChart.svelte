<script lang="ts">
  // Most watched genres. A bar opens the library filtered on that genre.
  import type { App } from '../../runtime/app';
  import { series } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import { barConfig, baseOptions, describeChart, drawChart, themeColor, type ChartHit } from './profile-charts';
  import type { NamedCount } from './types';

  let { app, genres }: { app: App; genres: NamedCount[] } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const labels = $derived(genres.map(item => item.name));
  const values = $derived(genres.map(item => item.count));

  function draw(charts: App['ChartHelper'], id: string) {
    const options = baseOptions();
    const { x, y } = options.scales;
    options.indexAxis = 'y';
    y.grid.display = false;
    x.grid = { color: themeColor('--border') };
    x.border.dash = [3, 3];
    x.ticks.precision = 0;
    x.ticks.maxTicksLimit = 5;
    options.layout = { padding: { left: 40, right: 30 } };
    options.datasets = { bar: { barThickness: 20 } };
    options.onClick = (_event: unknown, hits: ChartHit[]) => {
      const genre = hits[0] && genres[hits[0].index];
      if (genre) void app.Router.navigate('/media/all?genre=' + encodeURIComponent(genre.name));
    };
    drawChart(charts, id, barConfig(t('playback.plays'), labels, values, series(0), options));
  }
</script>

<div class="profile-chart profile-genres">
  {#if genres.length}
    <Chart {app} id="profile-genres-chart" role="img" aria-label={describeChart(labels, values)} {draw} />
  {:else}
    <div class="profile-empty">{t('common.noData')}</div>
  {/if}
</div>
