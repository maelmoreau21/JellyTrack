<script lang="ts">
  // Dialogs opened from a stream in progress. They outlive the list, redrawn when the data changes.
  import { useDashboard } from './context';
  import type { LiveStream } from './types';

  const { app, t, feed } = useDashboard();
  const { State, API, Toast, Modal } = app;
  const defaultTitle = t('ui.messageFromTheAdministrator');
  const readyMessages = [
    t('ui.theServerRestartsIn5Minutes'),
    t('ui.pleaseSwitchToDirectPlayOr'),
    t('ui.technicalMaintenanceInProgressOnThe'),
    t('ui.enjoyTheMovie'),
  ];

  let mediaTitle = $state('');
  // Filled by the field itself from its default value, which keeps the caret at the start.
  let title = $state<string>();
  let text = $state('');
  let seconds = $state(10);
  let stoppedMedia = $state('');

  export function askMessage(stream: LiveStream): void {
    if (!State.user?.isAdmin) return;
    mediaTitle = stream.mediaTitle || '';
    title = undefined;
    text = '';
    seconds = 10;
    Modal.showAction({
      title: t('ui.sendAMessageToName', { name: stream.user || stream.username || '' }),
      body: messageBody,
      confirmText: t('ui.sendToName', { name: stream.user || stream.username || '' }),
      cancelText: t('ui.cancel'),
      onConfirm: () => sendMessage(stream),
    });
  }

  async function sendMessage(stream: LiveStream) {
    const message = text.trim();
    if (!message) {
      Toast.error(t('ui.pleaseEnterAMessage'));
      return;
    }
    try {
      await API.postJSON('/api/jellyfin/send-message', {
        sessionId: stream.sessionId,
        serverId: stream.serverId || '',
        header: title || defaultTitle,
        message,
        text: message,
        timeoutMs: seconds * 1000,
      });
      Toast.success(t('ui.messageSentToJellyfin'));
    } catch (error) {
      Toast.error((error as Error).message);
    }
  }

  export function askStop(stream: LiveStream): void {
    if (!State.user?.isAdmin) return;
    stoppedMedia = stream.mediaTitle || t('common.unknownMedia');
    Modal.showAction({
      title: t('dashboard.killStream'),
      body: stopBody,
      confirmText: t('ui.stopPlayback'),
      cancelText: t('ui.cancel'),
      onConfirm: async () => {
        try {
          await API.postJSON('/api/jellyfin/kill-stream', { sessionId: stream.sessionId, serverId: stream.serverId || '' });
          Toast.success(t('ui.streamStopped'));
          void feed.loadStreams();
        } catch (error) {
          Toast.error((error as Error).message || t('ui.theStreamCouldNotBeStopped'));
        }
      },
    });
  }
</script>

<!-- The message comes first: the dialog gives the focus to its first field. -->
{#snippet messageBody()}
  <div class="u-fs-0_85 u-muted u-mb-0_75">{t('ui.thisMessagePopsUpAtOnce', { title: mediaTitle })}</div>
  <div class="u-mb-0_75">
    <span class="u-fs-0_75 u-fw-600 u-muted u-block u-mb-0_35">{t('ui.readyMadeMessages')}</span>
    <div class="canned-pills">
      {#each readyMessages as message, index (index)}
        <button type="button" class="canned-btn" data-canned-message={message} onclick={() => { text = message; }}>{message}</button>
      {/each}
    </div>
  </div>
  <div class="u-mb-0_75">
    <label class="u-fs-0_75 u-fw-600 u-block u-mb-0_25" for="send-msg-text">{t('ui.messageText')}</label>
    <textarea id="send-msg-text" class="form-input w-full u-resize-none" rows="3" placeholder={t('ui.writeYourMessage')} bind:value={text}></textarea>
  </div>
  <div class="u-mb-0_75">
    <label class="u-fs-0_75 u-fw-600 u-block u-mb-0_25" for="send-msg-header">{t('ui.popUpTitle')}</label>
    <input type="text" id="send-msg-header" class="form-input w-full" defaultValue={defaultTitle} bind:value={title}>
  </div>
  <div class="u-flex u-items-center u-justify-space-between u-fs-0_75 u-muted">
    <span>{t('ui.displayTime')}</span>
    <div class="u-flex u-gap-0_3">
      {#each [5, 10, 30] as delay (delay)}
        <button type="button" class={['time-pill-btn', { active: seconds === delay }]} id="btn-sec-{delay}" data-message-timeout={delay} onclick={() => { seconds = delay; }}>{delay}s</button>
      {/each}
    </div>
  </div>
{/snippet}

{#snippet stopBody()}
  <p>{t('ui.forceThisPlaybackToStop')} <b>{stoppedMedia}</b> ?</p>
{/snippet}
