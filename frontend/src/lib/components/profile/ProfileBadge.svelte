<script lang="ts">
  import Badge from '../playback/Badge.svelte';
  let { text, kind = '', title = '' }: { text: string | number; kind?: string; title?: string } = $props();
</script>

<Badge base="profile-badge" {text} {kind} {title} />
