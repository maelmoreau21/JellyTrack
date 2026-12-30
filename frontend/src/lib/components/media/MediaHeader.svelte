<script lang="ts">
  // Page title, optional total, and the server filter once the page has its answer.
  import ServerFilter from './ServerFilter.svelte';
  import type { MediaServices } from './services';

  let { s, title, icon = '', total = null, ready }: {
    s: MediaServices;
    title: string;
    /** Constant SVG markup. */
    icon?: string;
    total?: number | null;
    ready: boolean;
  } = $props();
</script>

<div class="page-header mr-header">
  <h1 class="page-title">{@html icon}{s.t(title)}</h1>
  {#if total != null}
    <span class="badge mr-header-count" id="mr-total">{s.count(total)} {s.t('recent.mediaCount')}</span>
  {/if}
</div>
<ServerFilter {s} {ready} />
