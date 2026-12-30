<script lang="ts">
  import { onMount, type Snippet } from 'svelte';

  let { title, closeLabel, size = '', onclose, children }: {
    title: string;
    closeLabel: string;
    size?: string;
    onclose: () => void;
    children: Snippet;
  } = $props();

  let element: HTMLDialogElement;
  export function close() { element.close(); }
  onMount(() => element.showModal());

  function closeOnBackdrop(event: MouseEvent) {
    if (event.target !== element) return;
    const box = element.getBoundingClientRect();
    if (event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom) element.close();
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog bind:this={element} class="history-session-dialog {size}" aria-labelledby="history-dialog-title" onclick={closeOnBackdrop} {onclose}>
  <div class="modal-header">
    <h2 id="history-dialog-title" class="modal-title">{title}</h2>
    <button type="button" class="btn btn-secondary btn-sm" data-close onclick={close}>{closeLabel}</button>
  </div>
  <div class="modal-body">{@render children()}</div>
</dialog>
