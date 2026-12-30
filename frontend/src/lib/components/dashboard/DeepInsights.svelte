<script lang="ts">
  // Rankings of media, genres, clients and people, with the playback telemetry.
  import { untrack } from 'svelte';
  import CardHeader from './CardHeader.svelte';
  import ChartCard from './ChartCard.svelte';
  import { deepCharts } from './analytics-charts';
  import { percent } from '../../runtime/styles';
  import { useDashboard } from './context';
  import type { CountedName, DeepData, RankedMedia } from './types';

  let { data }: { data: DeepData } = $props();

  const context = useDashboard();
  const { app: { I18n, Utils }, t, view } = context;
  const GENRE_COLORS = ['#38bdf8', '#22c55e', '#a855f7', '#f59e0b', '#ec4899', '#06b6d4', '#eab308', '#ef4444', '#6366f1', '#14b8a6'];

  const charts = $derived(deepCharts(context, data));
  const genres = $derived(data.topGenres || []);
  const mostPlayed = $derived(genres[0]?.plays || 1);
  // Computed once: the links describe the data on screen, not a filter still loading.
  const clients = untrack(() => (data.topClients || []).map(client => ({ ...client, logs: view.historyURL({ client: client.clientName || '' }) })));
</script>

{#snippet category(title: string, items: RankedMedia[] | undefined, empty: string)}
  <div class="card">
    <div class="card-header u-pb-0_5">
      <div class="card-title u-fs-0_95">{title}</div>
    </div>
    <div class="u-p-0_5-0_75-0_75 u-flex u-col u-gap-0_4">
      {#each items || [] as media, index (index)}
        <a class="category-media-item" href="/media?q={encodeURIComponent(media.title)}" data-link>
          <div class="u-flex u-items-center u-gap-0_4 u-overflow-hidden">
            <span class="u-fs-0_75 u-muted u-w-16px">{index + 1}.</span>
            <span class="u-fs-0_82 u-fw-600 u-nowrap u-overflow-hidden u-ellipsis" title={media.title}>{media.title}</span>
          </div>
          <span class="badge badge-secondary u-fs-0_7 u-font-monospace">{I18n.tn('count.plays', media.plays)} · {Utils.formatHours(media.duration)}</span>
        </a>
      {:else}
        <div class="text-muted-foreground text-xs u-p-0_5">{empty}</div>
      {/each}
    </div>
  </div>
{/snippet}

{#snippet figures(title: string, rows: CountedName[] | undefined)}
  <div class="app-surface-soft p-4 rounded-lg">
    <h4 class="u-fw-700 u-fs-0_85 u-mb-0_75">{title}</h4>
    <div class="ranking-list">
      {#each (rows || []).slice(0, 5) as row, index (index)}
        <div class="ranking-item">
          <span class="ranking-badge">#{index + 1}</span>
          <span class="ranking-name">{row.name}</span>
          <span class="ranking-value">{I18n.tn('count.plays', row.count)}</span>
        </div>
      {:else}
        <div class="text-muted-foreground text-sm">{t('common.noData')}</div>
      {/each}
    </div>
  </div>
{/snippet}

<div class="u-grid u-cols-2 u-gap-1 u-mb-1_25">
  {@render category(t('deepInsights.topMovies'), data.categorized?.movie, t('deepInsights.noMovies'))}
  {@render category(t('deepInsights.topSeries'), data.categorized?.series, t('deepInsights.noSeries'))}
  {@render category(t('deepInsights.topAlbums'), data.categorized?.album, t('deepInsights.noAlbums'))}
  {@render category(t('deepInsights.topBooks'), data.categorized?.book, t('deepInsights.noBooks'))}
</div>

{#if genres.length}
  <div class="card u-mb-1_25">
    <CardHeader title={t('deepInsights.topGenres')} subtitle={t('deepInsights.genresDesc')} />
    <div class="u-p-1">
      <div class="u-grid u-cols-fit-280 u-gap-1">
        {#each genres as genre, index (index)}
          <a class="u-flex u-items-center u-gap-0_6 u-fs-0_8" href="/media/all?genre={encodeURIComponent(genre.name)}" data-link>
            <span class="u-w-20px u-text-right u-muted">{index + 1}.</span>
            <div class="u-flex-1 u-minw-0">
              <div class="u-flex u-justify-space-between u-mb-0_25">
                <span class="u-fw-600 u-overflow-hidden u-ellipsis u-nowrap">{genre.name}</span>
                <span class="u-fs-0_75 u-muted u-ml-0_5 u-font-monospace">{I18n.tn('count.plays', genre.plays)} · {Utils.formatHours(genre.duration)}</span>
              </div>
              <div class="u-h-6px u-bg-track u-round-999px u-overflow-hidden">
                <div class="u-h-100pct u-round-999px u-animate-width" style:width={percent(Math.round((genre.plays / mostPlayed) * 100))} style:background={GENRE_COLORS[index % GENRE_COLORS.length]}></div>
              </div>
            </div>
          </a>
        {/each}
      </div>
    </div>
  </div>
{/if}

<div class="dash-grid-2 u-mb-1_25">
  <div class="card">
    <CardHeader title={t('deepInsights.topClients')} subtitle={t('deepInsights.topClientsDesc')} />
    <div class="ranking-list u-p-0_75-1-1">
      {#each clients as client, index (index)}
        <a href={client.logs} data-link class="ranking-item">
          <span class="ranking-badge">#{index + 1}</span>
          <span class="ranking-name">{client.clientName && client.clientName !== '?' ? client.clientName : t('common.unknown')}</span>
          <span class="ranking-value font-mono">{I18n.tn('count.plays', client.count)}</span>
        </a>
      {:else}
        <div class="text-muted-foreground text-sm u-p-1">{t('ui.noRecordedClient')}</div>
      {/each}
    </div>
  </div>
  <ChartCard id="chart-stream-methods" title={t('deepInsights.streamMethods')} subtitle={t('deepInsights.streamMethodsDesc')} height={260} draw={charts.streamMethods} />
</div>

<div class="dash-grid-2 u-mb-1_25">
  <ChartCard id="chart-resolution-matrix" title={t('deepInsights.resolutionMatrix')} subtitle={t('deepInsights.resolutionMatrixDesc')} height={260} draw={charts.resolutions} />
  <ChartCard id="chart-device-ecosystem" title={t('deepInsights.deviceEcosystem')} subtitle={t('deepInsights.deviceEcosystemDesc')} height={260} draw={charts.devices} />
</div>

<div class="dash-grid-2" style:margin-bottom="1.25rem">
  <ChartCard id="chart-deep-audio" title={t('granular.audioBreakdown')} subtitle={t('granular.audioBreakdownDesc')} height={300} draw={charts.audio} />
  <ChartCard id="chart-deep-subtitle" title={t('granular.subtitles')} subtitle={t('granular.subtitlesDesc')} height={300} draw={charts.subtitles} />
</div>

<div class="card">
  <CardHeader title={t('ui.leadingActorsDirectorsAndStudios')} subtitle={t('ui.mostWatchedPeopleOnYourServer')} />
  <div class="u-grid u-cols-fit-280 u-gap-1 u-p-1">
    {@render figures(t('deepInsights.topActors'), data.topActors)}
    {@render figures(t('deepInsights.topDirectors'), data.topDirectors)}
    {@render figures(t('deepInsights.topStudios'), data.topStudios)}
  </div>
</div>
