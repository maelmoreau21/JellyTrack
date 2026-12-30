<script lang="ts">
  // Dialog opened from a row of the history.
  import { onMount } from 'svelte';
  import type { App } from '../../runtime/app';
  import type { PlaybackItem } from '../playback/types';
  import ProfileTimeline from './ProfileTimeline.svelte';

  let { app, item, username, onclose }: { app: App; item: PlaybackItem; username: string; onclose: () => void } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const title = $derived(item.title || t('userProfile.playbackHistory'));
  let dialog: HTMLDialogElement;
  onMount(() => dialog.showModal());
</script>

<dialog bind:this={dialog} class="profile-dialog profile-session-modal" aria-label={title} {onclose}>
  <header>
    <h2>{title}</h2>
    <button type="button" class="profile-dialog-close" aria-label={t('common.close')} onclick={() => dialog.close()}>×</button>
  </header>
  <div class="profile-dialog-body">
    {#if item.mediaSubtitle}<p class="profile-caption profile-session-subtitle">{item.mediaSubtitle}</p>{/if}
    <p class="profile-session-user">{username} - {item.clientName || t('logs.unknown')}</p>
    <ProfileTimeline {app} {item} inDialog />
  </div>
</dialog>
