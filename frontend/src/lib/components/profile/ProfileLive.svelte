<script lang="ts">
  // Banner of the playback in progress, refreshed while the browser tab is visible.
  import { onMount, untrack } from 'svelte';
  import type { App } from '../../runtime/app';
  import { playMethod } from '../playback/method';
  import type { ActiveStream, ProfileData } from './types';

  let { app, data, userId }: { app: App; data: ProfileData; userId: string } = $props();

  const REFRESH_MS = 4000;
  const t = (key: string) => String(app.I18n.t(key));
  const signal = untrack(() => app.State.pageController.signal);
  const serverId = $derived(data.serverId || '');
  const address = $derived(`/api/users/${encodeURIComponent(data.id || userId)}/active-stream?serverId=${encodeURIComponent(serverId)}`);

  let stream = $state.raw<ActiveStream | null>(null);
  let refreshing = false;
  let timer: ReturnType<typeof setInterval> | undefined;

  const progress = $derived(Math.round(Math.max(0, Math.min(100, Number(stream?.progressPercent) || 0))));
  const method = $derived(playMethod(t, stream?.playMethod));
  const label = $derived(t(stream?.isPaused ? 'ui.playbackPaused' : 'ui.nowPlaying'));

  async function refresh() {
    if (document.hidden || signal.aborted || refreshing) return;
    refreshing = true;
    try {
      const answer = await app.API.getJSON<{ activeStream?: ActiveStream; stream?: ActiveStream }>(address);
      if (!signal.aborted) stream = answer.activeStream || answer.stream || null;
    } catch { /* The next refresh tries again. */ } finally { refreshing = false; }
  }

  function watch() {
    clearInterval(timer);
    if (document.hidden || signal.aborted) return;
    void refresh();
    timer = setInterval(refresh, REFRESH_MS);
  }
  onMount(() => {
    watch();
    return () => clearInterval(timer);
  });
</script>

<svelte:document onvisibilitychange={watch} />

<div id="profile-active-stream">
  {#key stream}
    {#if stream}
      <div class={['profile-live', stream.isPaused && 'profile-live-paused']}>
        <div class="profile-live-main">
          <span class="profile-live-dot"></span>
          <div>
            <h3>{label}</h3>
            <strong>{#if stream.itemId}<a href="/media/{encodeURIComponent(stream.itemId)}?serverId={encodeURIComponent(stream.serverId || serverId)}" data-link>{stream.mediaTitle}</a>{:else}{stream.mediaTitle}{/if}</strong>
            {#if stream.mediaSubtitle}<p>{stream.mediaSubtitle}</p>{/if}
            <p>{stream.clientName || t('ui.unknown')} ({stream.deviceName || t('ui.unknown')}) • <span title={method.hint || undefined}>{method.label}</span></p>
          </div>
        </div>
        <div class="profile-live-progress">
          <div><span>{label}</span><b>{progress}%</b></div>
          <progress value={progress} max="100">{progress}%</progress>
        </div>
      </div>
    {/if}
  {/key}
</div>
