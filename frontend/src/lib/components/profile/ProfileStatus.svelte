<script lang="ts">
  import type { App } from '../../runtime/app';
  import MethodBadge from '../playback/MethodBadge.svelte';
  import type { PlaybackItem } from '../playback/types';
  import ProfileBadge from './ProfileBadge.svelte';

  let { app, item }: { app: App; item: PlaybackItem } = $props();

  const t = (key: string) => String(app.I18n.t(key));
</script>

<div class="profile-badges">
  <MethodBadge {app} method={item.eventSource === 'download' ? 'Download' : item.playMethod} media={item} base="profile-badge" />
  {#if item.isReconnection}<ProfileBadge text={t('logs.reconnection')} kind="profile-info" />{/if}
  {#if Number(item.pauseCount) >= 2}<ProfileBadge text="{t('logs.colPauseCount')} ({item.pauseCount})" title={t('logs.colPauseCount')} kind="profile-warning" />{/if}
  {#if Number(item.audioChanges) > 0}<ProfileBadge text="{t('logs.colAudioChanges')} ({item.audioChanges})" title={t('logs.colAudioChanges')} kind="profile-info" />{/if}
  {#if Number(item.subtitleChanges) > 0}<ProfileBadge text="{t('logs.colSubtitleChanges')} ({item.subtitleChanges})" title={t('logs.colSubtitleChanges')} kind="profile-info" />{/if}
</div>
