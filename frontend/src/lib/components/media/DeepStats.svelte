<script lang="ts">
  // Directors, actors and studios with the most media. A name opens a search.
  import { onMount, untrack } from 'svelte';
  import Empty from './Empty.svelte';
  import Icon from './Icon.svelte';
  import PersonSearch from './PersonSearch.svelte';
  import type { IconName } from './icons';
  import { whileShown, type MediaServices } from './services';
  import type { DeepStats } from './types';

  let { s }: { s: MediaServices } = $props();
  const isShown = whileShown(untrack(() => s.app));

  const cards: { key: string; kind: string; icon: IconName }[] = [
    { key: 'topDirectors', kind: 'directors', icon: 'video' },
    { key: 'topActors', kind: 'actors', icon: 'person' },
    { key: 'topStudios', kind: 'studios', icon: 'studios' },
  ];

  let data = $state.raw<DeepStats | null>(null);
  let failure = $state('');
  let personSearch: PersonSearch;

  onMount(async () => {
    try {
      const params = s.query();
      params.set('catalogue', 'true');
      const answer = await s.app.API.getJSON<DeepStats & { deep?: DeepStats; insights?: DeepStats }>(`/api/stats/deep?${params}`);
      if (isShown()) data = answer.deep || answer.insights || answer;
    } catch (error) {
      if (isShown() && (error as Error).name !== 'AbortError') failure = `${s.t('error')}: ${(error as Error).message}`;
    }
  });
</script>

<div id="mr-deep-stats" aria-live="polite">
  {#if data}
    <div class="mr-deep-grid">
      {#each cards as { key, kind, icon } (key)}
        {const title = $derived(s.t(`deepInsights.${key}`))}
        <section class="card mr-deep-card mr-deep-{kind}">
          <header>
            <div><span class="mr-deep-icon"><Icon name={icon} /></span><h2>{title}</h2></div>
            <span class="mr-deep-trending"><Icon name="trendingUp" /></span>
          </header>
          <div>
            {#each data[key] || [] as row, index}
              <button type="button" class="mr-person-button mr-deep-row" data-person={row.name} onclick={() => personSearch.open(row.name)}>
                <span class="mr-deep-rank">{index + 1}</span>
                <span class="mr-deep-copy">
                  <strong>{row.name}</strong>
                  <small>{s.tn('count.titles', row.count)}</small>
                </span>
                <Icon name="chevron" />
              </button>
            {:else}
              <Empty {s} />
            {/each}
          </div>
        </section>
      {/each}
    </div>
  {:else}
    {failure || s.t('loading')}
  {/if}
</div>
<PersonSearch bind:this={personSearch} {s} />
