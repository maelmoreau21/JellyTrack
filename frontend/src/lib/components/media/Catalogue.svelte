<script lang="ts">
  // Every media with search, sorting and filters, or the recent additions.
  import { onMount, untrack } from 'svelte';
  import CatalogueControls from './CatalogueControls.svelte';
  import MediaHeader from './MediaHeader.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import Pager from './Pager.svelte';
  import Poster from './Poster.svelte';
  import { catalogueQuery, readCategories } from './catalogue';
  import { icons } from './icons';
  import { whileShown, type MediaServices } from './services';
  import type { CatalogueResult } from './types';

  let { s, recent, onfailure }: { s: MediaServices; recent: boolean; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let result = $state.raw<CatalogueResult | null>(null);
  const page = $derived(result ? Math.floor(result.offset / result.limit) + 1 : 1);
  const pages = $derived(result ? Math.max(1, Math.ceil(result.total / result.limit)) : 1);

  onMount(async () => {
    const params = s.query();
    try {
      const query = catalogueQuery(params, recent, readCategories(params, recent).extras);
      const answer = await s.app.API.getJSON<CatalogueResult>(`/api/media?${query}`);
      if (isShown()) result = answer;
    } catch (reason) {
      onfailure(reason);
    }
  });
</script>

{#if !recent}<MediaTabs app={s.app} active="media" />{/if}
<MediaHeader
  {s}
  title={recent ? 'recent.title' : 'media.allMedia'}
  icon={recent ? icons.recent : ''}
  total={recent ? result?.total ?? 0 : null}
  ready={result !== null}
/>
<div id="mr-catalogue-controls"><CatalogueControls {s} {recent} /></div>
<div id="mr-list" class={['mr-grid', { 'mr-recent-grid': recent }]}>
  {#if !result}
    <div class="skeleton mr-grid-loading" aria-label={s.t('loading')}></div>
  {:else if result.items.length}
    {#each result.items as media}
      <Poster {s} {media} {recent} badges={result.showLibraryMediaBadges} />
    {/each}
  {:else}
    <div class="mr-grid-empty">
      <h2>{s.t('recent.noMedia')}</h2>
      <p>{s.t(recent ? 'recent.noMediaDesc' : 'noResults')}</p>
    </div>
  {/if}
</div>
<div id="mr-pagination">{#if pages > 1}<Pager {s} {page} {pages} />{/if}</div>
