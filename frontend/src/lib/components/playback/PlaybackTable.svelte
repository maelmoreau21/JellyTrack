<script lang="ts">
  // Playback table with columns that can be moved and resized, and one details row per playback.
  // `prefix` selects the class names of the page that shows it.
  import type { Snippet } from 'svelte';
  import { clampWidth, type ColumnKey, type ColumnWidths } from './columns';
  import type { PlaybackItem } from './types';

  let { prefix, columns, labels, widths = $bindable(), minimumWidth, items, emptyText, rowLabel, cell, details, banner, onopen, onmove, onresized, ...rest }: {
    prefix: 'history' | 'profile';
    columns: readonly ColumnKey[];
    labels: Record<ColumnKey, string>;
    widths: ColumnWidths;
    minimumWidth: number;
    items: readonly PlaybackItem[];
    emptyText: string;
    rowLabel: (item: PlaybackItem) => string;
    cell: Snippet<[ColumnKey, PlaybackItem, { index: number; expanded: boolean; toggle: () => void }]>;
    /** Content of the details row. `opened` is false until the row has been opened once. */
    details: Snippet<[PlaybackItem, boolean]>;
    /** Full-width row shown above a playback. */
    banner?: Snippet<[number]>;
    onopen: (item: PlaybackItem) => void;
    onmove: (dragged: ColumnKey, target: ColumnKey) => void;
    onresized: () => void;
    class?: string;
  } = $props();

  /** Details rows opened at least once, and whether they are still open. */
  let expanded = $state<Record<number, boolean>>({});
  let dragged: ColumnKey | undefined;
  let resizing: { key: ColumnKey; origin: number; width: number } | undefined;

  function startDrag(event: DragEvent, key: ColumnKey) {
    dragged = key;
    event.dataTransfer?.setData('text/plain', key);
  }
  function drop(event: DragEvent, target: ColumnKey) {
    event.preventDefault();
    if (dragged && columns.includes(dragged)) onmove(dragged, target);
  }

  function startResize(event: PointerEvent & { currentTarget: HTMLElement }, key: ColumnKey) {
    event.preventDefault();
    event.stopPropagation();
    resizing = { key, origin: event.clientX, width: widths[key] };
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function resize(event: PointerEvent) {
    if (resizing) widths[resizing.key] = clampWidth(resizing.width + event.clientX - resizing.origin, minimumWidth);
  }
  function stopResize() {
    if (!resizing) return;
    resizing = undefined;
    onresized();
  }

  function clickRow(event: MouseEvent, item: PlaybackItem) {
    if (!(event.target as Element).closest('a, button')) onopen(item);
  }
  function pressRow(event: KeyboardEvent, item: PlaybackItem) {
    if (event.target !== event.currentTarget || !['Enter', ' '].includes(event.key)) return;
    event.preventDefault();
    onopen(item);
  }
</script>

<table {...rest}>
  <colgroup>
    {#each columns as key (key)}
      <col data-column={key} style:width="{widths[key]}px">
    {/each}
  </colgroup>
  <thead>
    <tr>
      {#each columns as key (key)}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <th
          scope="col"
          draggable="true"
          data-column={key}
          class={prefix === 'profile' ? `profile-col-${key}` : undefined}
          ondragstart={event => startDrag(event, key)}
          ondragover={event => event.preventDefault()}
          ondrop={event => drop(event, key)}
        >{labels[key]}<span
          class={prefix === 'profile' ? 'profile-column-resizer' : 'history-resizer'}
          data-resize={key}
          onpointerdown={event => startResize(event, key)}
          onpointermove={resize}
          onpointerup={stopResize}
          onpointercancel={stopResize}
        ></span></th>
      {/each}
    </tr>
  </thead>
  <tbody>
    {#each items as item, index}
      {@render banner?.(index)}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <tr data-session={index} tabindex="0" aria-label={rowLabel(item)} onclick={event => clickRow(event, item)} onkeydown={event => pressRow(event, item)}>
        {#each columns as key (key)}
          <td class="{prefix}-col-{key}">{@render cell(key, item, { index, expanded: Boolean(expanded[index]), toggle: () => { expanded[index] = !expanded[index]; } })}</td>
        {/each}
      </tr>
      <tr data-expanded={index} data-loaded={prefix === 'history' && index in expanded ? 'true' : undefined} class="{prefix}-expanded" hidden={!expanded[index]}>
        <td colspan={columns.length}>{@render details(item, index in expanded)}</td>
      </tr>
    {:else}
      <tr><td colspan={columns.length}><div class={prefix === 'profile' ? 'profile-empty' : 'empty-state'}>{emptyText}</div></td></tr>
    {/each}
  </tbody>
</table>
