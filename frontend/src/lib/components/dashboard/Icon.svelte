<script lang="ts">
  import { icons } from './icons';

  let { name, tone = '' }: { name: keyof typeof icons; tone?: string } = $props();
</script>

<svg class={['nav-icon', tone]} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">{@html icons[name]}</svg>
