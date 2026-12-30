<script lang="ts">
  // Deletion of the suggested movies, confirmed by typing a word.
  import { onMount } from 'svelte';
  import ActionButton from './ActionButton.svelte';
  import { number, type Admin } from './context';
  import type { CleanupMedia } from './types';

  let { admin, media, onclose, ondeleted }: {
    admin: Admin;
    media: CleanupMedia[];
    onclose: () => void;
    ondeleted: () => void;
  } = $props();
  const t = (key: string, params?: Record<string, string | number>) => admin.t('cleanup.' + key, params);

  const { bytes } = $derived(admin);

  let dialog: HTMLDialogElement;
  let input: HTMLInputElement;
  let confirmation = $state('');
  let busy = $state(false);
  let failure = $state('');

  const word = $derived(t('deleteConfirmWord'));
  const confirmed = $derived(confirmation.trim().toLocaleUpperCase() === word.trim().toLocaleUpperCase());
  const total = $derived(media.reduce((sum, item) => sum + number(item.size), 0));

  onMount(() => {
    dialog.showModal();
    input.focus();
  });

  // Same place as before in the document, outside the styles of the page.
  function toBody(node: HTMLElement) {
    document.body.append(node);
    return () => node.remove();
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (busy || !confirmed) return;
    const { API, Toast } = admin.app;
    busy = true;
    failure = '';
    try {
      const result = await API.postJSON<{ deletedCount: number; failed?: unknown[] }>(
        '/api/admin/cleanup/delete-stale-movies',
        { mediaIds: media.map(item => item.id), confirmation: 'DELETE' },
      );
      if (result.deletedCount > 0) Toast.success(admin.tn('count.moviesDeleted', result.deletedCount));
      else Toast.error(t('deleteToastNoop'));
      if (result.failed?.length) Toast.error(admin.tn('count.deletionsFailed', result.failed.length));
      dialog.close();
      ondeleted();
    } catch (error) {
      failure = (error as Error).message;
    } finally {
      busy = false;
    }
  }
</script>

<dialog
  class="ar-delete-dialog"
  aria-label={admin.tn('count.confirmMovieDeletion', media.length)}
  bind:this={dialog}
  {@attach toBody}
  oncancel={event => { if (busy) event.preventDefault(); }}
  {onclose}
>
  <form onsubmit={submit}>
    <header>
      <h2>{admin.tn('count.confirmMovieDeletion', media.length)}</h2>
      <p>{t('deleteDialogDescription', { size: bytes(total) })}</p>
    </header>
    <div class="ar-event-list">
      {#each media as item}
        <article class="ar-event"><strong>{item.title}</strong><small>{admin.relative(item.dateAdded || item.createdAt)} · {bytes(item.size)}</small></article>
      {/each}
    </div>
    <p class="ar-warning">{t('deleteDialogWarning')}</p>
    <label>{t('deleteDialogConfirmInputLabel', { word })}<input name="confirmation" autocomplete="off" disabled={busy} bind:this={input} bind:value={confirmation}></label>
    <p class="ar-error" role="alert" hidden={!failure}>{failure}</p>
    <footer>
      <ActionButton action="cancel" label={admin.t('common.cancel')} disabled={busy} onclick={() => dialog.close()} />
      <button type="submit" class="btn btn-danger" disabled={busy || !confirmed}>{t(busy ? 'deleteDialogDeleting' : 'deleteDialogConfirmButton')}</button>
    </footer>
  </form>
</dialog>
