<script lang="ts">
  let { text, kind = '', base = 'badge', title = '' }: { text: string | number; kind?: string; base?: string; title?: string } = $props();
</script>

<span class="{base} {kind}" title={title || undefined}>{text}</span>
