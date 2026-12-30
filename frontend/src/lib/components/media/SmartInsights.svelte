<script lang="ts">
  // Genres and artists worth adding, from what is watched most.
  import Empty from './Empty.svelte';
  import InsightCard from './InsightCard.svelte';
  import type { MediaServices } from './services';
  import type { Taste } from './types';

  let { s, taste }: { s: MediaServices; taste: Taste } = $props();

  const trackWidth = (percentage: unknown) => Math.min(100, Math.max(4, Number(percentage) || 0));
</script>

<InsightCard {s} kind="smart" icon="lightbulb" title="smartTitle" description="smartDesc" badge="smartBadge">
  <div class="mr-smart-recommendations">
    {#each taste.acquisitionSuggestions || [] as row}
      {const genre = $derived(row.kind === 'genre')}
      <article class="mr-suggestion">
        <div><span>{s.t('ui.measuredDemand')}</span></div>
        <h3>
          <a data-link href={s.link('/media/all', genre ? { genre: row.name } : { artist: row.name })}>{s.t(genre ? 'ui.expandTheNameCollection' : 'ui.completeTheNameCollection', { name: row.name })}</a>
        </h3>
        <p>{s.app.Utils.formatHours(row.hours)} · {s.tn('count.plays', row.plays)}</p>
        <footer>
          <span>{s.t('ui.shareOfTimeWatched')}</span>
          <strong>{row.scorePercent == null ? '—' : `${Math.round(row.scorePercent)}%`}</strong>
        </footer>
      </article>
    {:else}
      <Empty {s} message="media.noPlays" />
    {/each}
  </div>
  {#if taste.topGenres?.length}
    <h3 class="mr-insight-subtitle">{s.t('dominantGenres')}</h3>
    <div class="mr-smart-genres">
      {#each taste.topGenres.slice(0, 4) as row}
        <div>
          <a data-link href={s.link('/media/all', { genre: row.name })}>{row.name}</a>
          <span>{s.app.Utils.formatHours(row.hours ?? row.totalHours)} ({s.decimal(row.percentage)}%)</span>
          <div class="mr-smart-genre-track"><i style:width="{trackWidth(row.percentage)}%"></i></div>
        </div>
      {/each}
    </div>
  {/if}
</InsightCard>
