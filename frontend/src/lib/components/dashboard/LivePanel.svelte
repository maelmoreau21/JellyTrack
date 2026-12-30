<script lang="ts">
  import LiveStreamRow from './LiveStreamRow.svelte';
  import { useDashboard } from './context';
  import type { LiveStream } from './types';

  let { onmessage, onstop }: {
    onmessage: (stream: LiveStream) => void;
    onstop: (stream: LiveStream) => void;
  } = $props();

  const { app, t, feed } = useDashboard();
  const bandwidth = $derived(feed.streams.length && feed.bandwidthKnown && feed.bandwidth > 0 ? ` (${app.Utils.formatNumber(feed.bandwidth)} Mbps)` : '');
</script>

<section class="live-panel" id="dash-live-panel">
  <h2 class="live-heading">{t('dashboard.liveStreams')}<span id="dash-live-header-info">{app.I18n.tn('count.playingNow', feed.streams.length)}{bandwidth}</span></h2>
  <div id="dash-live-streams-body">
    {#if feed.streams.length === 0}
      <div class="live-none">{t('dashboard.noLiveStreams')}</div>
    {:else}
      <div class="live-list">
        {#each feed.streams as stream, index (index)}
          <LiveStreamRow {stream} onmessage={() => onmessage(stream)} onstop={() => onstop(stream)} />
        {/each}
      </div>
    {/if}
  </div>
</section>
