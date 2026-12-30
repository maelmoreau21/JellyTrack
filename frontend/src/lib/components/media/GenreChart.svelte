<script lang="ts">
  // Media by genre. Chart.js is loaded with this chart; a click on a bar opens the genre.
  import { onDestroy, onMount, untrack } from 'svelte';
  import { loadChartLibrary } from '../../runtime/chart-library';
  import Chart from '../Chart.svelte';
  import { createChart, genreChartConfig, recolorGenreChart, type ChartHelper, type ChartInstance } from './charts';
  import { whileShown, type MediaServices } from './services';
  import type { NamedCount } from './types';

  let { s, rows }: { s: MediaServices; rows: NamedCount[] } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let library = $state<'loading' | 'ready' | 'failed'>('loading');
  let failure = '';
  let chart: ChartInstance | undefined;

  onMount(() => {
    loadChartLibrary().then(
      () => { if (isShown()) library = 'ready'; },
      (error: Error) => {
        if (!isShown()) return;
        failure = error.message;
        library = 'failed';
      },
    );
  });

  function draw(charts: ChartHelper, id: string) {
    if (library === 'loading') return;
    if (library === 'failed') charts.showEmpty(id, failure);
    else if (!rows.length) charts.showEmpty(id, s.t('charts.noGenreData', {}, s.t('common.noData')));
    else chart = createChart(charts, id, genreChartConfig(charts, rows, s.t('media.totalMedia'), genre => s.app.Router.navigate(s.link('/media/all', { genre }))));
  }

  const themeObserver = new MutationObserver(() => {
    if (chart) recolorGenreChart(s.app.ChartHelper, chart, rows.length);
  });
  themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
  onDestroy(() => {
    themeObserver.disconnect();
    chart = undefined;
  });
</script>

<div class="mr-chart mr-genre-chart">
  <div class="mr-genre-canvas"><Chart app={s.app} id="mr-catalogue-genres" {draw} /></div>
</div>
