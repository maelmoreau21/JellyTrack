<script lang="ts">
  // Most played films, series and tracks, then directors, actors and studios.
  import { onMount, untrack } from 'svelte';
  import { icon } from '../../runtime/app';
  import MediaHeader from './MediaHeader.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import Ranking from './Ranking.svelte';
  import type { IconName } from './icons';
  import { whileShown, type MediaServices } from './services';
  import type { PopularResult } from './types';

  let { s, onfailure }: { s: MediaServices; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  const mediaRankings: { key: string; title: string; description: string; icon: IconName }[] = [
    { key: 'movies', title: 'deepInsights.topMovies', description: 'popularMoviesDesc', icon: 'Movie' },
    { key: 'series', title: 'deepInsights.topSeries', description: 'popularSeriesDesc', icon: 'Series' },
    { key: 'music', title: 'popularMusicTitle', description: 'popularMusicDesc', icon: 'music' },
  ];
  const personRankings: typeof mediaRankings = [
    { key: 'directors', title: 'deepInsights.topDirectors', description: 'popularDirectorsDesc', icon: 'directors' },
    { key: 'actors', title: 'deepInsights.topActors', description: 'popularActorsDesc', icon: 'actors' },
    { key: 'studios', title: 'deepInsights.topStudios', description: 'popularStudiosDesc', icon: 'studios' },
  ];

  let result = $state.raw<PopularResult | null>(null);

  onMount(async () => {
    try {
      const answer = await s.app.API.getJSON<PopularResult>(`/api/media/popular?${s.query()}`);
      if (isShown()) result = answer;
    } catch (reason) {
      onfailure(reason);
    }
  });
</script>

<MediaTabs app={s.app} active="popular" />
<MediaHeader {s} title="popularTitle" icon={icon('trophy')} ready={result !== null} />
<p class="mr-popular-subtitle">{s.t('popularSubtitle')}</p>
{#if !result}
  <div class="skeleton mr-loading"></div>
{:else}
  <div class="mr-ranking-grid">
    {#each mediaRankings as ranking (ranking.key)}
      <Ranking {s} kind={ranking.key} title={ranking.title} description={s.t(ranking.description)} icon={ranking.icon} rows={result[ranking.key] || []} />
    {/each}
  </div>
  <div class="mr-ranking-grid">
    {#each personRankings as ranking (ranking.key)}
      <Ranking {s} kind={ranking.key} title={ranking.title} description={s.t(ranking.description)} icon={ranking.icon} rows={result[ranking.key] || []} people />
    {/each}
  </div>
{/if}
