<script lang="ts">
  // Everything about one media. While its activity is loading, only the record is shown and buttons wait.
  import { onMount, tick, untrack } from 'svelte';
  import DetailActivity from './DetailActivity.svelte';
  import DetailBreadcrumb from './DetailBreadcrumb.svelte';
  import DetailChildren from './DetailChildren.svelte';
  import DetailCredits from './DetailCredits.svelte';
  import DetailHero from './DetailHero.svelte';
  import PersonSearch from './PersonSearch.svelte';
  import { detailQuery, withProviderDetail } from './detail';
  import { whileShown, type MediaServices } from './services';
  import type { MediaDetail, ProviderDetail } from './types';

  let { s, id, item, pending, activityError, onretry }: {
    s: MediaServices;
    id: string;
    item: MediaDetail;
    pending: boolean;
    activityError: string | null;
    onretry: () => void;
  } = $props();
  const isShown = whileShown(untrack(() => s.app));

  /** The record, completed when the media provider answers. */
  let record = $state.raw(untrack(() => item));
  let personSearch: PersonSearch;
  const searchPerson = (name: string) => { if (!pending) void personSearch.open(name); };

  onMount(() => {
    if (!pending) void loadProviderDetail();
  });

  // The local record is usable before the remote provider answers, and stays complete if it never does.
  async function loadProviderDetail() {
    try {
      const metadata = await s.app.API.getJSON<ProviderDetail>(`/api/media-metadata/${id}?${detailQuery(s)}`);
      if (!isShown() || !metadata.metadataSource) return;
      const container = document.querySelector('.main-wrapper');
      const position = [window.scrollX, window.scrollY, container?.scrollTop ?? 0] as const;
      record = withProviderDetail(item, metadata);
      await tick();
      window.scrollTo(position[0], position[1]);
      if (container) container.scrollTop = position[2];
    } catch { /* Provider failure leaves the complete local detail available. */ }
  }
</script>

{#if !pending && s.app.State.navigation.multiServer}
  <section class="card">
    <h3>{s.t('media.availableOn')}</h3>
    {#each item.availableServers || [] as server, index}{index ? ' · ' : ''}<a data-link href={`/media/${encodeURIComponent(server.mediaId)}?serverId=${encodeURIComponent(server.serverId)}`}>{server.name}</a>{/each}
  </section>
{/if}
<DetailBreadcrumb {s} {item} episodeCode={record.episodeCode} />
<DetailHero {s} item={record} {pending} onperson={searchPerson} />
<DetailCredits {s} item={record} onperson={searchPerson} />
<DetailChildren {s} {item} />
{#if pending}
  <div class="mr-deferred" aria-live="polite" role={activityError === null ? undefined : 'alert'}>
    {#if activityError === null}
      <div class="skeleton mr-loading" aria-label={s.t('loading')}></div>
    {:else}
      <p>{activityError}</p>
      <button type="button" class="btn btn-secondary" onclick={onretry}>{s.t('retry')}</button>
    {/if}
  </div>
{:else}
  <DetailActivity {s} {item} markers={record.markers} />
{/if}
<PersonSearch bind:this={personSearch} {s} />
