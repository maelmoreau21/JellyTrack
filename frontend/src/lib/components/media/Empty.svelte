<script lang="ts">
  import type { MediaServices } from './services';

  let { s, message = 'common.noData' }: { s: MediaServices; message?: string } = $props();
</script>

<div class="mr-empty">{s.t(message, {}, s.t('noResults'))}</div>
