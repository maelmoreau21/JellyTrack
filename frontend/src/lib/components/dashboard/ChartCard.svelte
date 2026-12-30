<script lang="ts">
  import type { ComponentProps, Snippet } from 'svelte';
  import Chart from '../Chart.svelte';
  import CardHeader from './CardHeader.svelte';
  import { useDashboard } from './context';

  let { id, title, subtitle, height, draw, banner }: {
    id: string;
    title: string;
    subtitle: string;
    height: 260 | 280 | 300 | 320 | 350;
    draw: ComponentProps<typeof Chart>['draw'];
    banner?: Snippet;
  } = $props();

  const { app } = useDashboard();
</script>

<div class="chart-card">
  <CardHeader {title} {subtitle} />
  {@render banner?.()}
  <div class="chart-wrap u-h-{height}px">
    <Chart {app} {id} {draw} />
  </div>
</div>
