<script lang="ts">
  import { overlays } from '../runtime/overlays.svelte';
</script>

<div id="toast-container" aria-live="polite">
  {#each overlays.toasts as toast (toast.id)}
    <div
      class="toast toast-{toast.type}"
      style:opacity={toast.leaving ? '0' : undefined}
      style:transform={toast.leaving ? 'translateY(10px)' : undefined}
    >{toast.message}</div>
  {/each}
</div>
