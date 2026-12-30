<script lang="ts">
  import Icon from './Icon.svelte';
  import type { IconName } from './icons';
  import type { MediaServices } from './services';

  let { s, label, value, note = '', icon = undefined }: { s: MediaServices; label: string; value: string; note?: string; icon?: IconName } = $props();
</script>

<div class="card mr-stat">
  <span>{s.t(label)}{#if icon}<i class="mr-stat-icon"><Icon name={icon} /></i>{/if}</span>
  <strong>{value}</strong>
  {#if note}<small>{note}</small>{/if}
</div>
