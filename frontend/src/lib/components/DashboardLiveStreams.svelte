<script lang="ts">
  import type { DashboardLiveContext, DashboardLiveStream } from '../dashboard-live-types';
  let { context }: { context: DashboardLiveContext } = $props();
  let override = $state<DashboardLiveContext | undefined>();
  const current = $derived(override ?? context);
  const t = (key: string) => current.t(key);
  const progress = (s: DashboardLiveStream) => Math.round(Math.min(100, Math.max(0, s.progressPercent || 0)));
  const mediaURL = (s: DashboardLiveStream) => `/media/${encodeURIComponent(s.mediaId || s.itemId || '')}?serverId=${encodeURIComponent(s.serverId || '')}`;
  function posterURL(s: DashboardLiveStream): string {
    const posterId = s.posterItemId || s.itemId;
    const params = new URLSearchParams({ itemId: posterId || '', type: 'Primary', maxWidth: '240' });
    if (s.serverId) params.set('serverId', s.serverId);
    if (s.itemId && s.itemId !== posterId) params.set('fallbackId', s.itemId);
    return `/api/jellyfin/image?${params.toString()}`;
  }
  const posterShape = (s: DashboardLiveStream) => ['Audio', 'Track', 'MusicAlbum'].includes(s.mediaType || '') ? 'square' : s.mediaType === 'Episode' ? 'wide' : '';
  const audioSub = (s: DashboardLiveStream) => [
    s.audioCodec ? `🔊 ${s.audioCodec.toUpperCase()}${s.audioLanguage ? ` (${s.audioLanguage})` : ''}` : '',
    s.subtitleCodec ? `💬 ${s.subtitleCodec.toUpperCase()}${s.subtitleLanguage ? ` (${s.subtitleLanguage})` : ''}` : '',
  ].filter(Boolean).join(' • ');
  const methodKeys: Record<string, string> = { DirectPlay: 'common.directPlay', DirectStream: 'common.directStream', Transcode: 'common.transcode' };
  const method = (s: DashboardLiveStream) => t(methodKeys[s.playMethod || ''] || '') || s.playMethod || t('common.unknown');
  const userName = (s: DashboardLiveStream) => s.user || s.username || t('common.unknown');
  const subtitle = (s: DashboardLiveStream) => s.mediaSubtitle || [s.seriesName, s.seasonName].filter(Boolean).join(' — ');
  export function update(next: DashboardLiveContext): void { override = next; }
</script>

{#if current.streams.length === 0}
  <div class="empty-state text-muted-foreground" style="padding:1rem;">{t('dashboard.noLiveStreams') || 'Aucun flux actif pour le moment.'}</div>
{:else}
  <div class="live-list">
    {#each current.streams as s}
      {@const pct = progress(s)}
      {@const audio = audioSub(s)}
      <article class="live-row" class:is-paused={s.isPaused}>
        <a href={mediaURL(s)} data-link class="live-poster {posterShape(s)}" tabindex="-1" aria-hidden="true">
          {#if s.posterItemId || s.itemId}<img src={posterURL(s)} data-hide-on-error alt="">{/if}
        </a>
        <div class="live-info">
          <a href={mediaURL(s)} data-link class="live-title">{s.mediaTitle || t('common.unknownMedia')}</a>
          {#if subtitle(s)}<div class="live-sub">{subtitle(s)}</div>{/if}
          <div class="live-who"><strong>{userName(s)}</strong><span>{[s.clientName, s.device].filter(Boolean).join(' · ')}</span></div>
          <div class="live-tags">
            <span class="badge {s.playMethod === 'Transcode' ? 'badge-warning' : 'badge-success'}" title={audio || undefined}>{method(s)}</span>
            {#if s.isPaused}<span class="badge badge-warning">⏸ {t('ui.playbackPaused')}</span>{/if}
            {#if s.versionName}<span class="badge badge-info">{s.versionName}</span>{/if}
            {#if current.multiServer}<span class="badge badge-info">{s.serverName || s.serverId} · {t(({ online: 'pluginHealth.online', offline: 'pluginHealth.offline' } as Record<string, string>)[s.serverStatus || ''] || 'common.unknown')}</span>{/if}
          </div>
        </div>
        <div class="live-actions">
          <button class="btn btn-secondary btn-sm" data-stream-action="message" data-session-id={s.sessionId} data-server-id={s.serverId || ''} data-user-name={s.user || s.username || ''} data-media-title={s.mediaTitle || ''} title={String(t('ui.showAPopUpOnThe'))} aria-label={String(t('ui.showAPopUpOnThe'))}>💬</button>
          {#if current.isAdmin}<button class="btn btn-secondary btn-sm live-stop" data-stream-action="kill" data-session-id={s.sessionId} data-server-id={s.serverId || ''} data-media-title={s.mediaTitle || ''} title={String(t('ui.endTheSession'))} aria-label={String(t('ui.endTheSession'))}>✕</button>{/if}
        </div>
        <div class="live-progress"><div class="live-track" role="progressbar" aria-label={s.mediaTitle || ''} aria-valuenow={pct} aria-valuemin="0" aria-valuemax="100"><div style="width:{pct}%"></div></div><span>{pct}%</span></div>
      </article>
    {/each}
  </div>
{/if}
