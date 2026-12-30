<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, description, children }: { title: string; description: string; children: Snippet } = $props();
</script>

<article class="settings-card">
  <header class="settings-card-header"><div><h2>{title}</h2><p>{description}</p></div></header>
  <div class="settings-card-content">{@render children()}</div>
</article>
