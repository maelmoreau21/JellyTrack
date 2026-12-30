<script lang="ts">
  import type { MediaServices } from './services';

  let { s, page, pages, parameter = 'page' }: { s: MediaServices; page: number; pages: number; parameter?: string } = $props();
</script>

<nav class="pager mr-pager" aria-label={s.t('page', { page, pages })}>
  <button class="btn btn-secondary btn-sm" data-mr-page={page - 1} data-key={parameter} disabled={page <= 1} onclick={() => s.update({ [parameter]: page - 1 })}>← {s.t('previous')}</button>
  <span>{s.t('page', { page, pages })}</span>
  <button class="btn btn-secondary btn-sm" data-mr-page={page + 1} data-key={parameter} disabled={page >= pages} onclick={() => s.update({ [parameter]: page + 1 })}>{s.t('next')} →</button>
</nav>
