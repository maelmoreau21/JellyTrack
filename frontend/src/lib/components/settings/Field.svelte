<script lang="ts">
  import type { Snippet } from 'svelte';

  let { label, hint = '', children }: { label: string; hint?: string; children: Snippet } = $props();
</script>

<label class="settings-field">
  <span>{label}</span>
  {@render children()}
  {#if hint}<small class="settings-help">{hint}</small>{/if}
</label>
