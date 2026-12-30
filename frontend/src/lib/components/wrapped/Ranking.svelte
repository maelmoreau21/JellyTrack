<script lang="ts">
  // The five first items of a list, with a bar relative to the first one.
  import type { App } from '../../runtime/app';
  import { percent } from '../../runtime/styles';
  import { itemSeconds } from './deck';
  import type { RankedItem, Translate, WrappedResponse } from './types';

  let { app, items, data, t }: { app: App; items: RankedItem[] | undefined; data: WrappedResponse; t: Translate } = $props();

  const best = $derived(Math.max(1, items?.[0] ? itemSeconds(items[0]) : 0));
  const serverName = (serverId: string) => (data.accounts || []).find(account => account.serverId === serverId)?.serverName || serverId;
</script>

{#if items?.length}
  <ol class="wrapped-ranked">
    {#each items.slice(0, 5) as item, index}
      <li>
        <i class="wrapped-rank-bar" aria-hidden="true" style:width={percent(Math.round(itemSeconds(item) / best * 100))}></i>
        <b>{index + 1}</b>
        <span>{item.title}{data.multiServer && item.serverId ? ` — ${serverName(item.serverId)}` : ''}</span>
        <small>{app.Utils.formatSeconds(itemSeconds(item))}</small>
      </li>
    {/each}
  </ol>
{:else}
  <p class="wrapped-no-data">{t('noData')}</p>
{/if}
