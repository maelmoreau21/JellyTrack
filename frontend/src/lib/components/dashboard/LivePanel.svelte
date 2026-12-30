<script lang="ts">
  import { icon } from '../../runtime/app';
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

<div class="card" id="dash-live-panel">
  <div class="card-header">
    <div class="card-title-group u-flex u-row u-justify-space-between u-items-center u-w-100pct">
      <div>
        <div class="card-title u-flex u-items-center u-gap-0_5">{@html icon('activity')} {t('dashboard.liveStreams')}</div>
        <div class="card-subtitle" id="dash-live-header-info">{app.I18n.tn('count.playingNow', feed.streams.length)}{bandwidth}</div>
      </div>
    </div>
  </div>
  <div id="dash-live-streams-body">
    {#if feed.streams.length === 0}
      <div class="empty-state text-muted-foreground u-p-1">{t('dashboard.noLiveStreams')}</div>
    {:else}
      <div class="live-list">
        {#each feed.streams as stream, index (index)}
          <LiveStreamRow {stream} onmessage={() => onmessage(stream)} onstop={() => onstop(stream)} />
        {/each}
      </div>
    {/if}
  </div>
</div>
