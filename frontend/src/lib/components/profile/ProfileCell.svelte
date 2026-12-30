<script lang="ts">
  import type { App } from '../../runtime/app';
  import type { ColumnKey } from '../playback/columns';
  import type { PlaybackItem } from '../playback/types';
  import ProfileBadge from './ProfileBadge.svelte';
  import ProfileStatus from './ProfileStatus.svelte';
  import { isAudio, isTranscode, resolutionName } from './format';
  import type { ProfileHistoryModel } from './profile-history.svelte';

  let { app, model, column, item, index, expanded, toggle }: {
    app: App;
    model: ProfileHistoryModel;
    column: ColumnKey;
    item: PlaybackItem;
    index: number;
    expanded: boolean;
    toggle: () => void;
  } = $props();

  const join = (values: unknown[], separator: string) => values.filter(Boolean).join(separator) || '—';

  let posterFailed = $state(false);
  const { Utils, State } = $derived(app);
  const started = $derived(item.startedAt ? new Date(item.startedAt) : null);
  const audio = $derived(isAudio(item));
  const shape = $derived(/episode/i.test(String(item.type)) ? 'episode' : audio ? 'audio' : 'movie');
  const poster = $derived('/api/jellyfin/image?id=' + encodeURIComponent(item.jellyfinMediaId || '') + '&type=Primary&maxWidth=160'
    + (item.serverId ? '&serverId=' + encodeURIComponent(item.serverId) : ''));
  const mediaLink = $derived('/media/' + encodeURIComponent(String(item.mediaId || item.jellyfinMediaId))
    + '?serverId=' + encodeURIComponent(item.serverId || model.serverId));
</script>

{#if column === 'date'}
  <div class="profile-date">
    <button
      type="button"
      data-expand={index}
      aria-expanded={expanded}
      aria-label={model.t('common.details')}
      disabled={model.loading}
      onclick={toggle}
    ><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg></button>
    <div>
      <b>{started ? started.toLocaleDateString(State.locale, { day: 'numeric', month: 'short' }) : '—'}</b>
      <p>{started ? started.toLocaleTimeString(State.locale, { hour: '2-digit', minute: '2-digit' }) : '—'}</p>
    </div>
  </div>
{:else if column === 'startedAt'}
  {started ? started.toLocaleTimeString(State.locale) : '—'}
{:else if column === 'endedAt'}
  {item.endedAt ? Utils.formatDateTime(item.endedAt) : '—'}
{:else if column === 'media'}
  <div class="profile-media">
    <div class="profile-poster profile-poster-{shape}">
      <span>{audio ? '♫' : '▶'}</span>
      {#if item.jellyfinMediaId && !posterFailed}
        <img alt="" loading="lazy" src={poster} onerror={() => { posterFailed = true; }}>
      {/if}
    </div>
    <div class="profile-media-title">
      <a href={mediaLink} data-link>{item.title || '—'}</a>
      {#if item.mediaSubtitle}<p>{item.mediaSubtitle}</p>{/if}
      <div class="profile-media-mobile">
        <ProfileBadge text={resolutionName(item.resolution)} />
        <ProfileStatus {app} {item} />
        <ProfileBadge text={item.isActuallyActive ? model.t('logs.inProgress') : Utils.formatMs(item.durationMs)} />
        <ProfileBadge text={item.clientName || '—'} />
      </div>
    </div>
  </div>
{:else if column === 'client'}
  <b>{item.clientName || '—'}</b>
{:else if column === 'user'}
  <a href="/users/{encodeURIComponent(model.jellyfinId)}" data-link>{model.username}</a>
{:else if column === 'resolution'}
  {#if audio}—{:else}<ProfileBadge text={resolutionName(item.resolution)} />{/if}
{:else if column === 'audioBitrate'}
  {Number(item.audioBitrateKbps) > 0 ? Utils.formatNumber(Number(item.audioBitrateKbps)) + ' kbps' : '—'}
{:else if column === 'status'}
  <ProfileStatus {app} {item} />
{:else if column === 'duration'}
  {#if item.isActuallyActive}<strong class="profile-warning">● {model.t('logs.inProgress')}</strong>{:else}{Utils.formatMs(item.durationMs)}{/if}
{:else if column === 'country'}
  {join([item.city, item.country].filter(value => value !== 'Unknown'), ', ')}
{:else if column === 'ip'}
  <code>{item.ipAddress || '—'}</code>
{:else if column === 'codecs'}
  {isTranscode(item) ? join([item.videoCodec && 'V: ' + item.videoCodec, item.audioCodec && 'A: ' + item.audioCodec], ' · ') : model.t('common.source')}
{:else}
  {Utils.formatNumber(Number(item[column]) || 0)}
{/if}
