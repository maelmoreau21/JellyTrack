<script lang="ts">
  // Series watched several episodes in a row during the last thirty days.
  import InsightCard from './InsightCard.svelte';
  import type { MediaServices } from './services';
  import type { BingeStats } from './types';

  let { s, stats }: { s: MediaServices; stats: BingeStats } = $props();

  const rows = $derived(stats.allBingedSeries || []);
  const leader = $derived(rows[0]);
  const seriesLink = (id: string) => s.link(`/media/${encodeURIComponent(id)}`);
</script>

<InsightCard {s} kind="binge" icon="flame" title="bingeTracker" description="bingeTrackerDesc" badge="last30Days">
  {#if leader}
    <div class="mr-binge-summary">
      <div>
        <span>{s.t('bingeTop')}</span>
        <strong><a data-link href={seriesLink(leader.seriesId)}>{leader.seriesTitle}</a></strong>
        <small>{s.tn('count.marathons', leader.totalBingeSessions)}</small>
      </div>
      <div>
        <span>{s.t('bingeIntensity')}</span>
        <strong>{s.decimal(leader.avgEpisodesPerSession)} <em>{s.t('bingeEpisodes')}</em></strong>
        <small>{s.t('bingeStreak', { count: s.count(leader.maxEpisodesInSingleRun) })}</small>
      </div>
      <div>
        <span>{s.t('bingeGlobal')}</span>
        <strong>{s.count(stats.totalBingeSessionsMonth)} <em>{s.tn('count.marathonsUnit', stats.totalBingeSessionsMonth)}</em></strong>
        <small>{s.t('bingeTopViewer', { name: leader.topBingerUsername || s.t('unknown') })}</small>
      </div>
    </div>
    <h3 class="mr-insight-subtitle">{s.t('bingeRanking')}</h3>
    <div class="mr-binge-ranking">
      {#each rows.slice(0, 4) as row, index}
        <article>
          <span class="mr-binge-rank">#{index + 1}</span>
          <div>
            <a data-link href={seriesLink(row.seriesId)}>{row.seriesTitle}</a>
            <small>{s.t('bingeRow', { average: s.decimal(row.avgEpisodesPerSession), max: s.count(row.maxEpisodesInSingleRun) })}</small>
          </div>
          <aside>
            <strong>{s.app.Utils.formatHours(row.totalHoursBunged)}</strong>
            <small>{s.tn('count.marathons', row.totalBingeSessions)}</small>
          </aside>
        </article>
      {/each}
    </div>
  {:else}
    <div class="mr-empty mr-binge-empty">{s.t('bingeEmpty')}</div>
  {/if}
</InsightCard>
