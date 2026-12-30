<script lang="ts">
  // Figures over the whole catalogue, for administrators.
  import { onMount, untrack } from 'svelte';
  import BingeInsights from './BingeInsights.svelte';
  import DeepStats from './DeepStats.svelte';
  import Empty from './Empty.svelte';
  import GenreChart from './GenreChart.svelte';
  import MediaHeader from './MediaHeader.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import Section from './Section.svelte';
  import SmartInsights from './SmartInsights.svelte';
  import { whileShown, type MediaServices } from './services';
  import type { AnalysisResult } from './types';

  let { s, onfailure }: { s: MediaServices; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let result = $state.raw<AnalysisResult | null>(null);
  const averageDuration = $derived(s.ms(Math.round((result?.averageDurationMs ?? NaN) / 60000) * 60000));
  const qualities = $derived([
    { name: '4K', label: s.t('media.4kLabel', {}, '4K UHD') },
    { name: '1440p', label: '1440p QHD' },
    { name: '1080p', label: '1080p FHD' },
    { name: '720p', label: '720p HD' },
    { name: 'SD', label: s.t('media.standardOther') },
  ].map(quality => ({ ...quality, count: (result?.quality || []).find(row => row.name === quality.name)?.count || 0 })));

  onMount(async () => {
    try {
      const answer = await s.app.API.getJSON<AnalysisResult>(`/api/media/analysis?${s.query()}`);
      if (isShown()) result = answer;
    } catch (reason) {
      onfailure(reason);
    }
  });
</script>

{#snippet total(label: string, value: string, description: string)}
  <div class="mr-analysis-subcard">
    <span>{s.t(label)}</span>
    <strong>{value}</strong>
    {#if description}<small>{s.t(description)}</small>{/if}
  </div>
{/snippet}

<MediaTabs app={s.app} active="analysis" />
<MediaHeader {s} title="media.deepAnalysisTitle" ready={result !== null} />
{#if !result}
  <div class="skeleton mr-loading"></div>
{:else}
  <div class="mr-analysis-overview">
    <section class="card mr-section mr-analysis-content">
      <div class="mr-section-heading">
        <h2>{s.t('media.statsContent')}</h2>
        <p>{s.t('media.statsContentDesc')}</p>
      </div>
      <div class="mr-analysis-subcards">
        {@render total('media.totalMedia', s.count(result.totalMedia), 'media.totalMediaDesc')}
        {@render total('media.uniqueGenres', s.count(result.uniqueGenres), '')}
        {@render total('media.avgDuration', averageDuration, 'media.avgDurationDesc')}
      </div>
    </section>
    <Section {s} title="media.videoQuality" description={s.t('media.videoQualityDesc')}>
      <div class="mr-quality-list">
        {#each qualities as quality (quality.name)}
          <a data-link href={s.link('/media/all', { resolution: quality.name })}>
            <span class="mr-quality-{quality.name}">{quality.label}</span>
            <strong>{s.count(quality.count)}</strong>
          </a>
        {/each}
      </div>
    </Section>
    <Section {s} title="media.libraryCollections" description={s.t('media.statsContentDesc')}>
      {#each (result.libraries || []).slice(0, 6) as library}
        <a data-link class="mr-list-row" href={s.link('/media/all', { library: library.name })}>
          <span>{library.name}</span>
          <strong>{s.count(library.count)}</strong>
        </a>
      {:else}
        <Empty {s} />
      {/each}
    </Section>
  </div>
  <Section {s} title="media.genreDiversity" description={s.t('media.genreDiversityDesc')}>
    <GenreChart {s} rows={(result.genres || []).slice(0, 10)} />
  </Section>
  <BingeInsights {s} stats={result.binge || {}} />
  <SmartInsights {s} taste={result.taste || {}} />
  <Section {s} title="media.deepStatsOverview" description={s.t('media.deepStatsOverviewDesc')}>
    <DeepStats {s} />
  </Section>
{/if}
