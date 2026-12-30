<script lang="ts">
  import type { Tone } from './context';

  let { value, tone = '' }: { value: string | number | undefined; tone?: Tone } = $props();
</script>

<span class="ar-badge {tone}">{value}</span>
