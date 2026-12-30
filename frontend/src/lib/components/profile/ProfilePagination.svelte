<script lang="ts">
  import type { HistoryView, ProfileHistoryModel } from './profile-history.svelte';

  let { model, view }: { model: ProfileHistoryModel; view: HistoryView } = $props();

  const page = $derived(view.page);
  const pages = $derived(view.pages);
  /** First, last, and the pages around the current one. */
  const visible = $derived(Array.from({ length: pages }, (_, index) => index + 1).filter(value => value === 1 || value === pages || Math.abs(value - page) <= 2));

  function address(target: number) {
    const params = new URLSearchParams(view.params);
    params.set('page', String(target));
    return location.pathname + '?' + params;
  }
  function open(event: MouseEvent, target: number) {
    event.preventDefault();
    event.stopPropagation();
    model.goToPage(target);
  }
</script>

{#snippet step(target: number, label: string, symbol: string)}
  <a href={address(target)} data-profile-page={target} class="btn btn-secondary btn-sm" aria-label={label} onclick={event => open(event, target)}>{symbol}</a>
{/snippet}

{#if pages > 1}
  <nav class="profile-pagination" aria-label="Pagination">
    {#if page > 1}{@render step(page - 1, model.t('common.previous'), '‹')}{/if}
    {#each visible as value, index (value)}
      {#if index > 0 && value - visible[index - 1]! > 1}<span>…</span>{/if}
      <a href={address(value)} data-profile-page={value} aria-current={value === page ? 'page' : undefined} onclick={event => open(event, value)}>{value}</a>
    {/each}
    {#if page < pages}{@render step(page + 1, model.t('common.next'), '›')}{/if}
    <span>{model.t('common.page')} {page} / {pages}</span>
  </nav>
{/if}
