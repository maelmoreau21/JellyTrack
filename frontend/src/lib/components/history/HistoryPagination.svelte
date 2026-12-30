<script lang="ts">
  import type { Pagination } from './history-model.svelte';

  let { pagination, t, onpage }: { pagination: Pagination; t: (key: string) => string; onpage: (page: number) => void } = $props();

  const current = $derived(pagination.current);
  const pages = $derived(pagination.pages);
  /** First, last, and the pages around the current one. */
  const visible = $derived([...new Set([1, pages, ...[-2, -1, 0, 1, 2].map(delta => current + delta).filter(page => page > 0 && page <= pages)])].sort((a, b) => a - b));
</script>

{#if current > 1}
  <button type="button" class="btn btn-secondary btn-sm" data-page={current - 1} onclick={() => onpage(current - 1)}>‹ {t('common.previous')}</button>
{/if}
{#each visible as page, index (page)}
  {#if index && page - visible[index - 1]! > 1}<span>…</span>{/if}
  <button type="button" class="btn {page === current ? 'btn-primary' : 'btn-secondary'} btn-sm" data-page={page} aria-current={page === current ? 'page' : undefined} onclick={() => onpage(page)}>{page}</button>
{/each}
{#if current < pages}
  <button type="button" class="btn btn-secondary btn-sm" data-page={current + 1} onclick={() => onpage(current + 1)}>{t('common.next')} ›</button>
{/if}
<span>{t('common.page')} {current} / {pages}</span>
