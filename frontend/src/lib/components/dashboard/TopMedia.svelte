<script lang="ts">
  // Most watched titles of the period, with their posters.
  import CardHeader from './CardHeader.svelte';
  import { useDashboard } from './context';
  import type { TopMedia } from './types';

  let { media }: { media: TopMedia[] } = $props();

  const { app, t } = useDashboard();
  const query = (values: Record<string, string>) => new URLSearchParams(values).toString();
</script>

<div class="card">
  <CardHeader title={t('dashboard.topMedia')} subtitle={t('dashboard.topMediaDesc')} />
  <div class="top-media">
    {#each media as item, index (index)}
      <a href="/media/{encodeURIComponent(item.id)}?{query({ serverId: item.serverId })}" data-link>
        <span class={['top-media-poster', { square: item.type === 'MusicAlbum' || item.type === 'Audio' }]}><img src="/api/jellyfin/image?{query({ itemId: item.jellyfinMediaId, serverId: item.serverId, type: 'Primary', maxWidth: '160' })}" alt="" loading="lazy" data-hide-on-error></span>
        <span class="top-media-title"><strong>{item.title}</strong><small>{app.I18n.tn('count.plays', item.plays)}</small></span>
        <span class="top-media-hours">{app.Utils.formatHours(item.hours)}</span>
      </a>
    {:else}
      <p class="empty-state">{t('ui.noPlaysInThisPeriod')}</p>
    {/each}
  </div>
</div>
