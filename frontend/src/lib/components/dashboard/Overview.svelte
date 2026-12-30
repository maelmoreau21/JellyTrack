<script lang="ts">
  // Overview blocks, in the order chosen by the administrator. The rest is in the detailed tab.
  import CardHeader from './CardHeader.svelte';
  import ChartCard from './ChartCard.svelte';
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
  const BLOCKS = { kpis: 0, mediaTypes: 1, volumes: 2, heatmap: 4, usersAndClients: 5, live: 6 };
  const DEFAULT_ORDER = [6, 0, 1, 2, 5, 4];
  const ORDER_KEY = 'JellyTrack-dashboard-order';

  const context = useDashboard();
  const { app, t } = context;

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
      // An order saved when the overview had more blocks still counts for the ones left.
      const kept = Array.isArray(saved) ? [...new Set<number>(saved)].filter(id => DEFAULT_ORDER.includes(id)) : [];
      if (kept.length === DEFAULT_ORDER.length) return kept;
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
          {:else if id === BLOCKS.heatmap}
            <YearHeatmap data={blocks.data} />
          {:else if id === BLOCKS.usersAndClients}
            {@render usersAndClients(blocks.data, blocks.charts.platforms)}
          {:else}
            <LivePanel {onmessage} {onstop} />
          {/if}
        </div>
      {/each}
    {/if}
  {/key}
</div>
