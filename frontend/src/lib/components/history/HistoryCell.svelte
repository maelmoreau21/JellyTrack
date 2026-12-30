<script lang="ts">
  import { icon, type App } from '../../runtime/app';
  import Badge from '../playback/Badge.svelte';
  import MethodBadge from '../playback/MethodBadge.svelte';
  import type { ColumnKey } from '../playback/columns';
  import { playMethod } from '../playback/method';
  import { positive } from '../playback/timeline';
  import type { PlaybackItem } from '../playback/types';
  import { mediaLink } from './format';

  let { app, column, item, multiServer, index, expanded, toggle }: {
    app: App;
    column: ColumnKey;
    item: PlaybackItem;
    multiServer: boolean;
    index: number;
    expanded: boolean;
    toggle: () => void;
  } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const language = document.documentElement.lang || 'fr';
  const join = (values: unknown[], separator: string) => values.filter(Boolean).join(separator) || '—';

  let posterFailed = $state(false);
  const started = $derived(new Date(item.startedAt as string));
  const isAudio = $derived(['Audio', 'Track', 'MusicTrack', 'MusicAlbum'].includes(item.type || ''));
  const isEpisode = $derived(item.type === 'Episode');
  const poster = $derived('/api/jellyfin/image?itemId=' + encodeURIComponent(item.jellyfinMediaId || '')
    + '&serverId=' + encodeURIComponent(item.serverId || '') + '&type=Primary&maxWidth=100&fallback=none'
    + (item.parentId ? '&fallbackId=' + encodeURIComponent(item.parentId) : ''));
  const method = $derived(item.eventSource === 'download' ? 'Download' : item.playMethod);
  const place = $derived(join([item.city, item.country].filter(value => value !== 'Unknown'), ', '));
  const codecs = $derived(join([
    item.audioCodec && `${item.audioCodec} ${item.audioLanguage || ''}`,
    item.subtitleCodec && `${item.subtitleCodec} ${item.subtitleLanguage || ''}`,
  ], ' / '));
</script>

{#if column === 'date'}
  <div class="history-date">
    <button type="button" class="history-expand" aria-expanded={expanded} aria-label={t('common.details')} data-expand={index} onclick={toggle}>{@html icon('down')}</button>
    <div>
      <span>{started.toLocaleDateString(language, { day: 'numeric', month: 'short' })}</span>
      <small>{started.toLocaleTimeString(language, { hour: '2-digit', minute: '2-digit' })}</small>
    </div>
    {#if item.anomalyFlags?.includes('new_country')}<Badge text={t('logs.smartNewCountryTag')} kind="badge-warning" />{/if}
  </div>
{:else if column === 'startedAt'}
  {app.Utils.formatDateTime(item.startedAt)}
{:else if column === 'endedAt'}
  {item.endedAt ? app.Utils.formatDateTime(item.endedAt) : item.isActuallyActive ? t('logs.inProgress') : '—'}
{:else if column === 'user'}
  {#if item.userId}
    <a href="/users/{encodeURIComponent(item.userId)}" data-link>{item.username || t('common.deletedUser')}</a>
  {:else}
    {t('common.deletedUser')}
  {/if}
{:else if column === 'media'}
  <div class="history-media">
    <span class="history-poster {isAudio ? 'history-poster-square' : isEpisode ? 'history-poster-wide' : ''}">
      {@html icon(isAudio ? 'music' : 'film')}
      {#if item.jellyfinMediaId && !posterFailed}
        <img loading="lazy" alt="" src={poster} class={isAudio ? 'history-audio-cover' : isEpisode ? 'history-episode-cover' : ''} onerror={() => { posterFailed = true; }}>
      {/if}
    </span>
    <div>
      <a href={mediaLink(item)} data-link>{item.title}</a>{#if multiServer}<Badge text={item.serverName || item.serverId || ''} kind="badge-secondary" />{/if}
      <div class="text-muted-foreground text-xs">{item.mediaSubtitle || item.library || ''}</div>
      {#if item.versionName}<Badge text={item.versionName} kind="badge-info" />{/if}
      <div class="history-mobile-info">{[item.resolution, playMethod(app.I18n.t, method, item).label, app.Utils.formatMs(item.durationMs), item.clientName].filter(Boolean).join(' · ')}</div>
    </div>
  </div>
{:else if column === 'client'}
  {join([item.clientName, item.deviceName], ' · ')}
{:else if column === 'ip'}
  <span class="history-mono">{item.ipAddress || '—'}</span>{#if item.anomalyFlags?.includes('ip_burst')}<Badge text={t('logs.manyAttempts')} kind="badge-warning" />{/if}
{:else if column === 'country'}
  {place}
{:else if column === 'status'}
  <MethodBadge {app} {method} media={item} /><!-- No space between badges.
  -->{#if item.isReconnection}<Badge text={t('logs.reconnection')} kind="badge-info" />{/if}<!--
  -->{#if positive(item.pauseCount) >= 2}<Badge text="{t('logs.colPauseCount')} ({item.pauseCount})" kind="badge-secondary" />{/if}
{:else if column === 'resolution'}
  {['Audio', 'Track', 'AudioBook'].includes(item.type || '') ? '—' : item.resolution || '—'}
{:else if column === 'audioBitrate'}
  {Number(item.audioBitrateKbps) > 0 ? `${Math.round(Number(item.audioBitrateKbps))} kbps` : '—'}
{:else if column === 'codecs'}
  {codecs}
{:else if column === 'duration'}
  {#if item.isActuallyActive}<Badge text={t('logs.inProgress')} kind="badge-success" />{:else}{app.Utils.formatMs(item.durationMs)}{/if}
{:else}
  {positive(item[column])}
{/if}
