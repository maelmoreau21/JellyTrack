<script lang="ts" generics="Row">
  import type { Snippet } from 'svelte';

  let { headers, rows, row, empty = '' }: { headers: string[]; rows: Row[]; row: Snippet<[Row]>; empty?: string } = $props();
</script>

<div class="ar-table-scroll">
  <table class="ar-table">
    <thead><tr>{#each headers as header}<th scope="col">{header}</th>{/each}</tr></thead>
    <tbody>
      {#each rows as item}
        <tr>{@render row(item)}</tr>
      {:else}
        <tr><td class="ar-table-empty" colspan={headers.length}>{empty}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
