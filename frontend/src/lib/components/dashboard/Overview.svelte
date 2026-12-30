<script lang="ts">
  // Overview blocks, in the order chosen by the administrator.
  import Chart from '../Chart.svelte';
  import CardHeader from './CardHeader.svelte';
  import ChartCard from './ChartCard.svelte';
  import HourCharts from './HourCharts.svelte';
  import Icon from './Icon.svelte';
  import Kpis from './Kpis.svelte';
  import LivePanel from './LivePanel.svelte';
  import MediaTypeCards from './MediaTypeCards.svelte';
  import YearHeatmap from './YearHeatmap.svelte';
  import { releaseFocus } from '../../runtime/focus';
  import { useDashboard } from './context';
  import { overviewCharts } from './overview-charts';
  import type { DashboardData, LiveStream } from './types';

  let { data, onmessage, onstop }: {
    data: DashboardData | undefined;
    onmessage: (stream: LiveStream) => void;
    onstop: (stream: LiveStream) => void;
  } = $props();

  // The saved order keeps these numbers. Live playback comes first: it is what people open the dashboard for.
  const BLOCKS = { kpis: 0, mediaTypes: 1, volumes: 2, libraryPlays: 3, heatmap: 4, usersAndClients: 5, live: 6, hours: 7, habits: 8, serverLoad: 9 };
  const DEFAULT_ORDER = [6, 0, 1, 2, 3, 4, 5, 7, 8, 9];
  const ORDER_KEY = 'JellyTrack-dashboard-order';

  const context = useDashboard();
  const { app, t, view } = context;

  let order = $state.raw(savedOrder());
  let editing = $state(false);
  // Any of these changes rebuilds the blocks, with their charts, as one page.
  const blocks = $derived(data && { data, order, editing, charts: overviewCharts(context, data) });
  $effect.pre(() => {
    if (blocks) releaseFocus('#dash-draggable-container');
  });

  function savedOrder(): number[] {
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(ORDER_KEY) || 'null');
      const complete = Array.isArray(saved) && saved.length === DEFAULT_ORDER.length && DEFAULT_ORDER.every(id => saved.includes(id));
      if (complete) return saved;
    } catch { /* An unreadable order is ignored. */ }
    return DEFAULT_ORDER;
  }

  function move(from: number, to: number) {
    const next = [...order];
    [next[from], next[to]] = [next[to]!, next[from]!];
    localStorage.setItem(ORDER_KEY, JSON.stringify(next));
    order = next;
  }

  function toggleEditing() {
    if (data) editing = !editing;
  }
</script>

{#snippet usersAndClients(current: DashboardData, draw: ReturnType<typeof overviewCharts>['platforms'])}
  <div class="dash-grid-2">
    <div class="card">
      <CardHeader title={t('dashboard.loyalUsers')} subtitle={t('dashboard.loyalUsersDesc')} />
      <div class="ranking-list" id="dash-top-users-list">
        {#each (current.topUsers || []).slice(0, 5) as user, index (index)}
          <a href="/users/{encodeURIComponent(user.id || user.jellyfinUserId || '')}" data-link class="ranking-item">
            <span class="ranking-badge">#{index + 1}</span>
            <div class="ranking-name"><span class="u-fw-700">{user.username}</span></div>
            <span class="ranking-value">{app.Utils.formatHours(user.hours)}</span>
          </a>
        {:else}
          <div class="text-muted-foreground text-sm u-p-1">{t('ui.noRecordedActivity')}</div>
        {/each}
      </div>
    </div>
    <ChartCard id="chart-platform-dist" title={t('dashboard.clientEcosystem')} subtitle={t('dashboard.clientEcosystemDesc')} height={280} {draw} />
  </div>
{/snippet}

{#snippet habits(charts: ReturnType<typeof overviewCharts>)}
  <div class="u-grid u-cols-fit-320 u-gap-1_25">
    <div class="chart-card u-col-span-1 u-minw-0">
      <div class="card-header">
        <div class="card-title-group u-flex u-row u-justify-space-between u-items-center u-w-100pct">
          <div>
            <div class="card-title">{t('dashboard.monthlyTime')}</div>
            <div class="card-subtitle">{t('dashboard.monthlyTimeDesc')}</div>
          </div>
          <div class="u-flex u-items-center u-gap-0_4">
            <button class="btn btn-secondary btn-sm" id="btn-monthly-prev-year" onclick={() => view.monthlyYear--}>◀</button>
            <span class="app-chip font-bold" id="monthly-current-year">{view.monthlyYear}</span>
            <button class="btn btn-secondary btn-sm" id="btn-monthly-next-year" onclick={() => view.monthlyYear++}>▶</button>
          </div>
        </div>
      </div>
      <div class="chart-wrap u-h-260px">
        <Chart {app} id="chart-monthly-watch" draw={charts.months} />
      </div>
    </div>
    <ChartCard id="chart-completion-ratio" title={t('dashboard.completionRate')} subtitle={t('dashboard.completionRateDesc')} height={260} draw={charts.completion} />
    <ChartCard id="chart-client-category" title={t('dashboard.clientFamilies')} subtitle={t('dashboard.clientFamiliesDesc')} height={260} draw={charts.clientFamilies} />
  </div>
{/snippet}

<div class="draggable-toolbar">
  <button class={['btn btn-sm', editing ? 'btn-primary' : 'btn-secondary']} id="btn-toggle-draggable-edit" onclick={toggleEditing}>
    <Icon name="grip" />
    <span id="draggable-edit-label">{editing ? t('draggable.finishEdit') : t('draggable.editOrder')}</span>
  </button>
</div>

<div class="draggable-dashboard" id="dash-draggable-container">
  {#key blocks}
    {#if blocks}
      {#each blocks.order as id, index (id)}
        <div class={['draggable-block-wrapper', { 'is-editing': blocks.editing }]} data-block-id={id}>
          {#if blocks.editing}
            <div class="draggable-block-controls">
              <button class="draggable-move-btn" data-action="up" data-index={index} disabled={index === 0} title={t('draggable.moveUp')} aria-label={t('draggable.moveUp')} onclick={() => move(index, index - 1)}>▲</button>
              <button class="draggable-move-btn" data-action="down" data-index={index} disabled={index === blocks.order.length - 1} title={t('draggable.moveDown')} aria-label={t('draggable.moveDown')} onclick={() => move(index, index + 1)}>▼</button>
            </div>
          {/if}
          {#if id === BLOCKS.kpis}
            <Kpis data={blocks.data} />
          {:else if id === BLOCKS.mediaTypes}
            <MediaTypeCards data={blocks.data} />
          {:else if id === BLOCKS.volumes}
            <div class="bento-volumes-grid">
              <ChartCard id="chart-composed-trend" title={t('dashboard.volumeHistory')} subtitle={t('dashboard.volumeHistoryDesc')} height={350} draw={blocks.charts.volumes} />
              <ChartCard id="chart-category-pie" title={t('dashboard.categoryBreakdown')} subtitle={t('dashboard.categoryBreakdownDesc')} height={350} draw={blocks.charts.categories} />
            </div>
          {:else if id === BLOCKS.libraryPlays}
            <ChartCard id="chart-library-plays" title={t('dashboard.libraryPlays')} subtitle={t('dashboard.libraryPlaysDesc')} height={320} draw={blocks.charts.libraryPlays} />
          {:else if id === BLOCKS.heatmap}
            <YearHeatmap data={blocks.data} />
          {:else if id === BLOCKS.usersAndClients}
            {@render usersAndClients(blocks.data, blocks.charts.platforms)}
          {:else if id === BLOCKS.live}
            <LivePanel {onmessage} {onstop} />
          {:else if id === BLOCKS.hours}
            <HourCharts charts={blocks.charts} />
          {:else if id === BLOCKS.habits}
            {@render habits(blocks.charts)}
          {:else}
            <ChartCard id="chart-server-load" title={t('dashboard.serverLoad')} subtitle={t('dashboard.serverLoadDesc')} height={280} draw={blocks.charts.serverLoad} />
          {/if}
        </div>
      {/each}
    {/if}
  {/key}
</div>
