<script lang="ts" generics="Row">
  import type { Snippet } from 'svelte';
  import Empty from './Empty.svelte';
  import type { MediaServices } from './services';

  let { s, columns, rows, row }: {
    s: MediaServices;
    /** Title key, then the class that hides the column on small screens. */
    columns: [title: string, className?: string][];
    rows: Row[];
    row: Snippet<[item: Row, index: number]>;
  } = $props();
</script>

{#if rows.length}
  <div class="mr-table-scroll">
    <table class="table mr-table">
      <thead>
        <tr>{#each columns as [title, className]}<th class={className}>{s.t(title)}</th>{/each}</tr>
      </thead>
      <tbody>
        {#each rows as item, index}{@render row(item, index)}{/each}
      </tbody>
    </table>
  </div>
{:else}
  <Empty {s} message="mediaProfile.noSession" />
{/if}
