<script lang="ts">
  import { untrack } from 'svelte';
  import { icon } from '../../runtime/app';
  import { playMethod } from '../playback/method';
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData } = $props();

  const { app, t, view, feed } = useDashboard();
  const { formatNumber, formatHours } = app.Utils;
  const direct = playMethod(t, 'DirectPlay');
  // As the figures, the link and the period describe the data on screen, not a filter still loading.
  const { history, allTime } = untrack(() => ({ history: view.historyURL(), allTime: view.range === 'all' }));

  const previous = (count: string | number) => t('ui.vsCountPreviousPeriod', { count });
</script>

{#snippet growth(percent: number | undefined)}
  {#if percent !== undefined && percent !== 0}
    <span class="badge {percent >= 0 ? 'badge-success' : 'badge-danger'} u-fs-0_7">{percent > 0 ? '+' : ''}{formatNumber(Math.round(percent * 10) / 10)}%</span>
  {/if}
{/snippet}

<div class="stat-grid-5">
  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('dashboard.activeStreams')}</span>
      {@html icon('activity')}
    </div>
    <div class="stat-num metric-glow-emerald" id="dash-active-streams">{feed.activeCount}</div>
    <div class="stat-desc">{t('dashboard.managedByServer')}</div>
  </div>

  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('dashboard.totalPlays')}</span>
      {@html icon('playCircle')}
    </div>
    <div class="u-flex u-items-center u-gap-0_5">
      <div class="stat-num metric-glow-cyan">{formatNumber(data.totalPlays || data.views || 0)}</div>
      {@render growth(data.playsGrowth)}
    </div>
    <div class="stat-desc">{data.previousPlays && data.previousPlays > 0 ? previous(data.previousPlays) : t('ui.selectedPeriod')}</div>
  </div>

  <div class="stat-card-modern" title={direct.hint}>
    <div class="stat-header">
      <span class="stat-title">{direct.label}</span>
      <Icon name="monitor" tone="text-violet" />
    </div>
    <div class="stat-num metric-glow-violet">{data.directPlayPercent || 0}%</div>
    <div class="stat-desc">{t('dashboard.directPlayDesc')}</div>
  </div>

  <a href={history} data-link class="stat-card-modern u-decoration-none u-c-inherit">
    <div class="stat-header">
      <span class="stat-title">{t('dashboard.globalTime')}</span>
      <Icon name="clock" tone="text-amber" />
    </div>
    <div class="u-flex u-items-center u-gap-0_5">
      <div class="stat-num metric-glow-amber">{formatHours(data.hoursWatched || Math.round((data.durationMs || 0) / 3600000))}</div>
      {@render growth(data.hoursGrowth)}
    </div>
    <div class="stat-desc">{data.previousHoursWatched && data.previousHoursWatched > 0 ? previous(formatHours(data.previousHoursWatched)) : t('ui.overallTotal')}</div>
  </a>

  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('dashboard.activeUsersTitle')}</span>
      <Icon name="users" tone="text-pink" />
    </div>
    <div class="u-flex u-items-center u-gap-0_5">
      <div class="stat-num metric-glow-emerald">{formatNumber(data.currentActiveUsers ?? 0)}</div>
      {@render growth(data.activeUsersGrowth)}
    </div>
    <div class="stat-desc">{!allTime && data.previousActiveUsers && data.previousActiveUsers > 0 ? previous(data.previousActiveUsers) : t('ui.outOfCountRegistered', { count: data.totalUsers ?? data.users ?? 0 })}</div>
  </div>
</div>
