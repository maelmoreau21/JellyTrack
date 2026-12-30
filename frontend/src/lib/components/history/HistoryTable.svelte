<script lang="ts">
  import type { App } from '../../runtime/app';
  import PlaybackTable from '../playback/PlaybackTable.svelte';
  import type { ColumnKey } from '../playback/columns';
  import type { PlaybackItem } from '../playback/types';
  import HistoryCell from './HistoryCell.svelte';
  import HistoryTimeline from './HistoryTimeline.svelte';
  import { MINIMUM_WIDTH, type HistoryModel, type HistoryView } from './history-model.svelte';

  let { app, model, view, onopen }: { app: App; model: HistoryModel; view: HistoryView; onopen: (item: PlaybackItem) => void } = $props();
</script>

{#snippet banner(index: number)}
  {#if view.banners.has(index)}
    <tr class="history-party"><td colspan={view.columns.length}>{view.banners.get(index)}</td></tr>
  {/if}
{/snippet}

{#snippet cell(column: ColumnKey, item: PlaybackItem, row: { index: number; expanded: boolean; toggle: () => void })}
  <HistoryCell {app} {column} {item} multiServer={model.multiServer} {...row} />
{/snippet}

{#snippet details(item: PlaybackItem, opened: boolean)}
  <!-- Built on first opening: hidden timelines would add tens of thousands of unused nodes. -->
  {#if opened}<HistoryTimeline {app} {item} />{/if}
{/snippet}

<PlaybackTable
  prefix="history"
  class="table"
  columns={view.columns}
  labels={model.labels}
  bind:widths={model.widths}
  minimumWidth={MINIMUM_WIDTH}
  items={view.items}
  emptyText={model.t('logs.noResults')}
  rowLabel={item => model.t('common.details') + ': ' + item.title}
  {cell}
  {details}
  {banner}
  {onopen}
  onmove={(dragged, target) => model.moveColumn(dragged, target)}
  onresized={() => model.saveColumns()}
/>
