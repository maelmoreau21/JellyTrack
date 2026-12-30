<script lang="ts">
  // The shared dialog: confirmations, small forms, details.
  import { flushSync, untrack } from 'svelte';
  import { on } from 'svelte/events';
  import { overlays, Toast } from '../runtime/overlays.svelte';

  const FOCUSABLE = 'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex="0"]';

  let backdrop = $state<HTMLElement>();
  let content = $state<HTMLElement>();
  let cancelButton = $state<HTMLElement>();
  const dialog = $derived(overlays.dialog);

  function close() {
    flushSync(() => { overlays.open = false; });
  }

  async function confirm() {
    const current = overlays.dialog;
    if (!current || current.busy) return;
    current.busy = true;
    try {
      if (current.onConfirm && await current.onConfirm() === false) return;
      if (overlays.open && overlays.dialog === current) close();
    } catch (error) {
      Toast.error((error as Error).message);
    } finally {
      current.busy = false;
    }
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
    if (event.key !== 'Tab') return;
    const targets = [...backdrop!.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(element => element.getClientRects().length);
    const first = targets[0];
    const last = targets.at(-1);
    if (!first || !last) return;
    const outside = !backdrop!.contains(document.activeElement);
    if (event.shiftKey && (document.activeElement === first || outside)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && (document.activeElement === last || outside)) {
      event.preventDefault();
      first.focus();
    }
  }

  $effect(() => {
    if (!overlays.open) return;
    return untrack(() => {
      const previous = document.activeElement as HTMLElement | null;
      // Added on opening, after the listeners of the page.
      const removeKeyboard = on(document, 'keydown', onkeydown);
      const removeBackdrop = on(backdrop!, 'click', event => { if (event.target === backdrop) close(); });
      const target = content!.querySelector<HTMLElement>('input, textarea, select') ?? cancelButton!;
      // The buttons fade in: one that still counts as hidden refuses the focus for a few frames.
      let frame = 0;
      const deadline = performance.now() + 500;
      const retry = () => {
        if (document.activeElement !== previous || performance.now() > deadline) return;
        target.focus();
        frame = requestAnimationFrame(retry);
      };
      retry();
      return () => {
        cancelAnimationFrame(frame);
        removeKeyboard();
        removeBackdrop();
        if (previous?.isConnected) previous.focus();
      };
    });
  });
</script>

<div class={['modal-backdrop', overlays.open && 'open']} id="action-modal" role="dialog" aria-modal="true" aria-labelledby="action-modal-title" bind:this={backdrop}>
  <div class="modal-box">
    <div class="modal-header">
      <h2 class="modal-title" id="action-modal-title">{dialog?.title ?? 'JellyTrack'}</h2>
      <button class="btn btn-icon btn-sm" id="action-modal-close" data-i18n-aria-label="common.close" aria-label="Close" onclick={close}>✕</button>
    </div>
    <div class="modal-body" id="action-modal-body" bind:this={content}>
      {#key dialog}{@render dialog?.body?.()}{/key}
    </div>
    <div class="modal-footer" id="action-modal-footer">
      <button class="btn btn-secondary" id="action-modal-cancel" bind:this={cancelButton} onclick={close}>{dialog?.cancelText}</button>
      <button class="btn btn-primary" id="action-modal-confirm" disabled={dialog?.busy} onclick={confirm}>{dialog?.confirmText}</button>
    </div>
  </div>
</div>
