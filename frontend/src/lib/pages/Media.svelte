<script lang="ts">
  // Library pages: catalogue, recent additions, collections, rankings, analysis, artists and media.
  import { onMount, untrack } from 'svelte';
  import type { App } from '../runtime/app';
  import Analysis from '../components/media/Analysis.svelte';
  import Artist from '../components/media/Artist.svelte';
  import Catalogue from '../components/media/Catalogue.svelte';
  import Collections from '../components/media/Collections.svelte';
  import Detail from '../components/media/Detail.svelte';
  import MediaTabs from '../components/MediaTabs.svelte';
  import Popular from '../components/media/Popular.svelte';
  import { createMediaServices } from '../components/media/services';

  let { app, path }: { app: App; path: string } = $props();
  const s = untrack(() => createMediaServices(app));
  const { signal } = untrack(() => app.State.pageController);

  let failure = $state<string | null>(null);

  onMount(() => {
    if (path === '/media') void app.Router.navigate(`/media/all${window.location.search}`);
  });

  function onfailure(reason: unknown) {
    const error = reason as Error;
    if (error.name !== 'AbortError' && !signal.aborted) failure = error.message;
  }
</script>

{#if failure !== null}
  <MediaTabs app={s.app} />
  <div class="mr-error" role="alert">
    <h1>{s.t('error')}</h1>
    <p>{failure}</p>
    <button type="button" id="mr-retry" class="btn btn-secondary" onclick={() => { failure = null; }}>{s.t('retry')}</button>
  </div>
{:else}
  <!-- An answer that cannot be shown is a failure like any other. -->
  <svelte:boundary onerror={onfailure}>
    {#if path === '/recent' || path === '/media/all'}
      <Catalogue {s} recent={path === '/recent'} {onfailure} />
    {:else if path === '/media/collections'}
      <Collections {s} {onfailure} />
    {:else if path === '/media/popular'}
      <Popular {s} {onfailure} />
    {:else if path === '/media/analysis'}
      <Analysis {s} {onfailure} />
    {:else if path.startsWith('/media/artist/')}
      <Artist {s} encodedName={path.slice('/media/artist/'.length)} {onfailure} />
    {:else if path !== '/media'}
      <Detail {s} encodedId={path.slice('/media/'.length)} {onfailure} />
    {/if}
  </svelte:boundary>
{/if}
