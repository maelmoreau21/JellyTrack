<script lang="ts">
  // Share of complete, partial and abandoned playbacks. The legend hides and shows each part.
  import type { App } from '../../runtime/app';
  import { token } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import { axisColor, baseOptions, describeChart, drawChart, themeColor, type ChartInstance } from './profile-charts';
  import type { CompletionShare } from './types';

  let { app, completion }: { app: App; completion: CompletionShare[] } = $props();

  const COLORS: Record<string, string> = { completed: 'accent', partial: 'series-4', abandoned: 'destructive' };
  const t = (key: string, fallback = '') => String(app.I18n.t(key) || fallback);

  // Chart.js draws clockwise: the reversed order keeps the counterclockwise
  // arrangement starting at 3 o'clock, without changing values or labels.
  const parts = $derived(completion.filter(item => item.value > 0).reverse().map((item, index) => ({
    index, value: item.value, label: t('dashboard.' + item.name, item.name), color: token(COLORS[item.name] || 'muted-foreground'),
  })));
  const labels = $derived(parts.map(part => part.label));
  const values = $derived(parts.map(part => part.value));
  const legend = $derived([...parts].sort((a, b) => a.label.localeCompare(b.label, app.State.locale)));

  let chart: ChartInstance | undefined;
  let hidden = $state<Record<number, boolean>>({});
  const someHidden = $derived(parts.some(part => hidden[part.index]));

  function visibleTotal(instance: ChartInstance) {
    return instance.data.datasets[0]!.data.reduce((sum, value, index) => sum + (instance.getDataVisibility(index) ? Number(value) : 0), 0);
  }
  const percentage = (value: number, total: number) => total ? Math.round(value / total * 100) : 0;

  /** Name and share of the hovered part, written on the chart itself. */
  function drawActiveLabel(instance: ChartInstance, canvas: Element) {
    const active = instance.getActiveElements()[0];
    if (!active) return;
    const { ctx } = instance;
    const { x, y } = active.element;
    const { fontFamily } = getComputedStyle(canvas);
    const value = Number(instance.data.datasets[0]!.data[active.index]) || 0;
    ctx.save();
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillStyle = themeColor('--foreground') || '#e5eefb';
    ctx.font = '600 13px ' + fontFamily;
    ctx.fillText(instance.data.labels[active.index]!, x, y - 8, 116);
    ctx.fillStyle = axisColor();
    ctx.font = '11px ' + fontFamily;
    ctx.fillText(`${value} (${percentage(value, visibleTotal(instance))}%)`, x, y + 12, 116);
    ctx.restore();
  }

  function draw(charts: App['ChartHelper'], id: string) {
    const { scales: _, ...options } = baseOptions();
    Object.assign(options, { rotation: 90, radius: 90, cutout: '66.6666667%', layout: { padding: 12 } });
    options.plugins.tooltip.callbacks = {
      label: (context: { chart: ChartInstance; label: string; parsed: number }) => `${context.label}: ${app.I18n.tn('count.plays', context.parsed)} (${percentage(context.parsed, visibleTotal(context.chart))}%)`,
    };
    const activeLabel = { id: 'profileCompletionLabel', afterDraw: (instance: ChartInstance & { canvas: Element }) => drawActiveLabel(instance, instance.canvas) };
    chart = drawChart(charts, id, {
      type: 'doughnut',
      data: { labels, datasets: [{ data: values, backgroundColor: parts.map(part => part.color), borderWidth: 0, spacing: parts.length > 1 ? 3 : 0, hoverOffset: 8 }] },
      options,
      plugins: [activeLabel],
    });
  }

  function toggle(index: number) {
    // At least one part stays visible.
    if (!hidden[index] && parts.filter(part => !hidden[part.index]).length === 1) return;
    chart?.toggleDataVisibility(index);
    chart?.update();
    hidden[index] = !hidden[index];
  }

  function showAll() {
    for (const part of parts) if (hidden[part.index]) chart?.toggleDataVisibility(part.index);
    chart?.update();
    hidden = {};
  }
</script>

<div class="profile-completion-reset" hidden={!someHidden}><button type="button" onclick={showAll}>{t('dashboard.showAll')}</button></div>
<div class="profile-chart profile-completion">
  {#if parts.length}
    <Chart {app} id="profile-completion-chart" role="img" aria-label={describeChart(labels, values)} {draw} />
  {:else}
    <div class="profile-empty">{t('dashboard.noDurationData')}</div>
  {/if}
</div>
<div class="profile-legend" id="profile-completion-legend">
  {#each legend as part (part.index)}
    <button type="button" data-legend={part.index} aria-pressed={!hidden[part.index]} onclick={() => toggle(part.index)}><span style:background={part.color}></span>{part.label}</button>
  {/each}
</div>
