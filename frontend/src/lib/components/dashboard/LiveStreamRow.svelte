<script lang="ts">
  import MethodBadge from '../playback/MethodBadge.svelte';
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { LiveStream } from './types';

  let { stream, onmessage, onstop }: { stream: LiveStream; onmessage: () => void; onstop: () => void } = $props();

  const { app, t } = useDashboard();
  const { State } = app;
  const statusKeys: Record<string, string> = { online: 'pluginHealth.online', offline: 'pluginHealth.offline' };

  /** Left out until the server has been checked. */
  const serverStatus = $derived(t(statusKeys[stream.serverStatus || ''] || ''));

  const percent = $derived(Math.round(Math.min(100, Math.max(0, stream.progressPercent || 0))));
  const media = $derived(`/media/${encodeURIComponent(stream.mediaId || stream.itemId || '')}?serverId=${encodeURIComponent(stream.serverId || '')}`);
  const subtitle = $derived(stream.mediaSubtitle || [stream.seriesName, stream.seasonName].filter(Boolean).join(' — '));

  const poster = $derived.by(() => {
    const id = stream.posterItemId || stream.itemId;
    if (!id) return '';
    const params = new URLSearchParams({ itemId: id, type: 'Primary', maxWidth: '240' });
    if (stream.serverId) params.set('serverId', stream.serverId);
    if (stream.itemId && stream.itemId !== id) params.set('fallbackId', stream.itemId);
    return `/api/jellyfin/image?${params}`;
  });

  const posterShape = $derived.by(() => {
    if (['Audio', 'Track', 'MusicAlbum'].includes(stream.mediaType || '')) return 'square';
    return stream.mediaType === 'Episode' ? 'wide' : '';
  });

  const track = (codec?: string, language?: string) => codec ? `${codec.toUpperCase()}${language ? ` (${language})` : ''}` : '';
  const tracks = $derived([
    track(stream.audioCodec, stream.audioLanguage),
    track(stream.subtitleCodec, stream.subtitleLanguage),
  ].filter(Boolean).join(' • '));
</script>

<article class={['live-row', { 'is-paused': stream.isPaused }]}>
  <a href={media} data-link class="live-poster {posterShape}" tabindex="-1" aria-hidden="true">
    {#if poster}<img src={poster} data-hide-on-error alt="">{/if}
  </a>
  <div class="live-info">
    <a href={media} data-link class="live-title">{stream.mediaTitle || t('common.unknownMedia')}</a>
    {#if subtitle}<div class="live-sub">{subtitle}</div>{/if}
    <div class="live-who"><strong>{stream.user || stream.username || t('common.unknown')}</strong><span>{[stream.clientName, stream.device].filter(Boolean).join(' · ')}</span></div>
    <div class="live-tags">
      <MethodBadge {app} method={stream.playMethod} note={tracks} />
      {#if stream.isPaused}<span class="badge badge-warning">{t('ui.playbackPaused')}</span>{/if}
      {#if stream.versionName}<span class="badge badge-info">{stream.versionName}</span>{/if}
      {#if State.navigation.multiServer}<span class="badge">{[stream.serverName || stream.serverId, serverStatus].filter(Boolean).join(' · ')}</span>{/if}
    </div>
  </div>
  <div class="live-actions">
    <button
      class="btn btn-secondary btn-sm"
      data-stream-action="message"
      data-session-id={stream.sessionId}
      data-server-id={stream.serverId || ''}
      data-user-name={stream.user || stream.username || ''}
      data-media-title={stream.mediaTitle || ''}
      title={t('ui.showAPopUpOnThe')}
      aria-label={t('ui.showAPopUpOnThe')}
      onclick={onmessage}
    ><Icon name="message" /></button>
    {#if State.user?.isAdmin}
      <button
        class="btn btn-secondary btn-sm live-stop"
        data-stream-action="kill"
        data-session-id={stream.sessionId}
        data-server-id={stream.serverId || ''}
        data-media-title={stream.mediaTitle || ''}
        title={t('ui.endTheSession')}
        aria-label={t('ui.endTheSession')}
        onclick={onstop}
      ><Icon name="close" /></button>
    {/if}
  </div>
  <div class="live-progress">
    <div class="live-track" role="progressbar" aria-label={stream.mediaTitle || ''} aria-valuenow={percent} aria-valuemin="0" aria-valuemax="100"><div style:width="{percent}%"></div></div>
    <span>{percent}%</span>
  </div>
</article>
