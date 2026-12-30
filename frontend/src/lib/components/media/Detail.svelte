<script lang="ts">
  // Film, series, season, episode, album, track or book. The record comes first,
  // the activity in a second and slower answer that replaces the whole page.
  import { flushSync, onMount, untrack } from 'svelte';
  import { loadChartLibrary } from '../../runtime/chart-library';
  import DetailView from './DetailView.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import { detailQuery } from './detail';
  import { whileShown, type MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, encodedId, onfailure }: { s: MediaServices; encodedId: string; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let item = $state.raw<MediaDetail | null>(null);
  let pending = $state.raw(true);
  let activityError = $state<string | null>(null);
  let layout = $state.raw<HTMLElement>();
  /** Encoded for an address. */
  let id = $state.raw('');

  onMount(async () => {
    try {
      id = encodeURIComponent(decodeURIComponent(encodedId));
      const params = s.query();
      params.delete('metadata');
      params.set('part', 'header');
      const heading = await s.app.API.getJSON<MediaDetail>(`/api/media-metadata/${id}?${params}`);
      if (!isShown()) return;
      item = heading;
      void loadActivity();
    } catch (reason) {
      onfailure(reason);
    }
  });

  async function loadActivity() {
    activityError = null;
    try {
      const complete = await s.app.API.getJSON<MediaDetail>(`/api/media/${id}?${detailQuery(s)}`);
      if (!isShown()) return;
      await loadChartLibrary();
      if (!isShown()) return;
      const container = layout?.closest('.main-wrapper');
      const scrollTop = container?.scrollTop ?? 0;
      item = complete;
      pending = false;
      flushSync();
      if (container) container.scrollTop = scrollTop;
    } catch (error) {
      if (isShown() && (error as Error).name !== 'AbortError') activityError = (error as Error).message;
    }
  }
</script>

{#key item}
  <MediaTabs app={s.app} />
  <div class="mr-detail-layout" bind:this={layout}>
    {#if !item}
      <div class="skeleton mr-loading"></div>
    {:else}
      <DetailView {s} {id} {item} {pending} {activityError} onretry={loadActivity} />
    {/if}
  </div>
{/key}
