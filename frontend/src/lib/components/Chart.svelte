<script lang="ts">
  import { onDestroy } from 'svelte';
  import type { App } from '../runtime/app';

  // The canvas belongs to Svelte, the drawing to Chart.js through the shared helper.
  // `draw` runs after mounting, then again whenever reactive values it reads change.
  let { app, id, draw, ...rest }: {
    app: App;
    id: string;
    draw: (charts: App['ChartHelper'], id: string) => void;
    [attribute: string]: unknown;
  } = $props();

  $effect(() => { draw(app.ChartHelper, id); });
  onDestroy(() => app.ChartHelper.destroy(id));
</script>

<canvas {id} {...rest}></canvas>
