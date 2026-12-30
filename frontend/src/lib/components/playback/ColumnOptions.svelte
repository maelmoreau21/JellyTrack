<script lang="ts">
  // One checkbox per available column; at least two columns stay visible.
  import { COLUMN_KEYS, toggleColumn, type ColumnKey } from './columns';

  let { columns, labels, onchange, ...rest }: {
    columns: ColumnKey[];
    labels: Record<ColumnKey, string>;
    onchange: (columns: ColumnKey[]) => void;
    class: string;
  } = $props();

  function toggle(input: HTMLInputElement, key: ColumnKey) {
    const next = toggleColumn(columns, key, input.checked);
    if (next) onchange(next);
    else input.checked = true;
  }
</script>

<div {...rest}>
  {#each COLUMN_KEYS as key (key)}
    <label><input type="checkbox" value={key} checked={columns.includes(key)} onchange={event => toggle(event.currentTarget, key)}>{labels[key]}</label>
  {/each}
</div>
