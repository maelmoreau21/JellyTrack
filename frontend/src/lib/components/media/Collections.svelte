<script lang="ts">
  // Libraries with their content. The previews take longer to compute and arrive in a second answer.
  import { onMount, untrack, type Snippet } from 'svelte';
  import Empty from './Empty.svelte';
  import Icon from './Icon.svelte';
  import LibraryCard from './LibraryCard.svelte';
  import MediaHeader from './MediaHeader.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import { countLabel, libraryDuration, searchLibraries, totalContent } from './collections';
  import type { IconName } from './icons';
  import { whileShown, type MediaServices } from './services';
  import type { CollectionsResult, Library } from './types';

  let { s, onfailure }: { s: MediaServices; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let overview = $state.raw<CollectionsResult | null>(null);
  let libraries = $state.raw<Library[]>([]);
  let previewsPending = $state(true);
  let previewError = $state<string | null>(null);
  let search = $state('');

  const totals = $derived(overview?.totals || {});
  const content = $derived(totalContent(overview?.collections || []));
  const visible = $derived(searchLibraries(s, libraries, search));

  onMount(async () => {
    try {
      const params = s.query();
      params.set('part', 'overview');
      const answer = await s.app.API.getJSON<CollectionsResult>(`/api/media/collections?${params}`);
      if (!isShown()) return;
      libraries = answer.collections || [];
      overview = answer;
      void loadPreviews();
    } catch (reason) {
      onfailure(reason);
    }
  });

  async function loadPreviews() {
    previewError = null;
    try {
      const details = await s.app.API.getJSON<CollectionsResult>(`/api/media/collections?${s.query()}`);
      if (!isShown()) return;
      libraries = details.collections || [];
      previewsPending = false;
    } catch (error) {
      if (isShown() && (error as Error).name !== 'AbortError') previewError = (error as Error).message;
    }
  }

  function filter(value: string) {
    search = value.trim();
    previewError = null;
  }
</script>

{#snippet stat(label: string, description: string, icon: IconName, value: Snippet)}
  <div class="card mr-stat">
    <header><span><Icon name={icon} />{s.t(label)}</span></header>
    <div class="mr-collection-stat-content">
      {@render value()}
      <p><Icon name="info" />{s.t(description)}</p>
    </div>
  </div>
{/snippet}

{#snippet volume()}<strong>{s.bytes(totals.sizeBytes)}</strong>{/snippet}

{#snippet contents()}
  <strong class="mr-content-total">
    {#each content as row, index (row.type)}{#if index}<span>{', '}</span>{/if}<span class="mr-content-{row.type}">{countLabel(s, row)}</span>{:else}{s.count(totals.items)}{/each}
  </strong>
{/snippet}

{#snippet time()}<strong>{libraryDuration(s, totals.durationMs)}</strong>{/snippet}

<MediaTabs app={s.app} active="collections" />
<div class="mr-collections-page">
  <MediaHeader {s} title="media.libraryCollections" ready={overview !== null} />
  {#if !overview}
    <div class="skeleton mr-loading" aria-label={s.t('loading')}></div>
  {:else}
    <div class="mr-stats mr-collections-stats">
      {@render stat('media.statsVolume', 'media.statsVolumeDesc', 'drive', volume)}
      {@render stat('media.statsContent', 'media.statsContentDesc', 'library', contents)}
      {@render stat('media.statsTime', 'media.statsTimeDesc', 'clock', time)}
    </div>
    <div class="mr-library-heading">
      <div>
        <h2><Icon name="database" />{s.t('media.libraryDetailsTitle')}</h2>
        <p>{s.tn('count.libraries', overview.collections?.length)}</p>
      </div>
      <div class="mr-library-search">
        <Icon name="search" />
        <input
          id="mr-library-search"
          class="form-input"
          type="search"
          placeholder={s.t('media.searchLibrary')}
          aria-label={s.t('media.searchLibrary')}
          oninput={event => filter(event.currentTarget.value)}
        >
      </div>
    </div>
    <div id="mr-collections" class="mr-collection-grid">
      {#key libraries}
        {#each visible as library (library)}
          <LibraryCard {s} {library} {previewsPending} {previewError} onretry={loadPreviews} />
        {:else}
          <Empty {s} />
        {/each}
      {/key}
    </div>
  {/if}
</div>
