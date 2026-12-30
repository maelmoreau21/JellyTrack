<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, description, class: className = '', children }: { title: string; description: string; class?: string; children: Snippet } = $props();
</script>

<article class="profile-card {className}">
  <header class="profile-card-heading">
    <h3>{title}</h3>
    <p>{description}</p>
  </header>
  <div class="profile-card-body">{@render children()}</div>
</article>
