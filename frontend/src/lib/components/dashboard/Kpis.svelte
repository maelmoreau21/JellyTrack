<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { playMethod } from '../playback/method';
  import { useDashboard } from './context';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData } = $props();

  const { app, t, view } = useDashboard();
  const { formatNumber, formatHours } = app.Utils;
  const direct = playMethod(t, 'DirectPlay');
  // As the figures, the link and the period describe the data on screen, not a filter still loading.
  const { history, allTime } = untrack(() => ({ history: view.historyURL(), allTime: view.range === 'all' }));

  const previous = (count: string | number) => t('ui.vsCountPreviousPeriod', { count });
  const plays = $derived(data.previousPlays && data.previousPlays > 0 ? previous(data.previousPlays) : t('ui.selectedPeriod'));
  const hours = $derived(data.previousHoursWatched && data.previousHoursWatched > 0 ? previous(formatHours(data.previousHoursWatched)) : t('ui.overallTotal'));
  const users = $derived(!allTime && data.previousActiveUsers && data.previousActiveUsers > 0 ? previous(data.previousActiveUsers) : t('ui.outOfCountRegistered', { count: data.totalUsers ?? data.users ?? 0 }));
</script>

{#snippet growth(percent: number | undefined)}
  {#if percent !== undefined && percent !== 0}
    <span class={['kpi-growth', percent > 0 ? 'is-up' : 'is-down']}>{percent > 0 ? '↑' : '↓'} {formatNumber(Math.abs(Math.round(percent * 10) / 10))} %</span>
  {/if}
{/snippet}

<div class="kpi-strip">
  <div class="kpi">
    <span class="kpi-icon tone-cyan"><Icon name="play" /></span>
    <span class="kpi-label">{t('dashboard.totalPlays')}</span>
    <span class="kpi-value">{formatNumber(data.totalPlays || data.views || 0)}{@render growth(data.playsGrowth)}</span>
    <span class="kpi-note">{plays}</span>
  </div>
  <a href={history} data-link class="kpi">
    <span class="kpi-icon tone-amber"><Icon name="clock" /></span>
    <span class="kpi-label">{t('dashboard.globalTime')}</span>
    <span class="kpi-value">{formatHours(data.hoursWatched || Math.round((data.durationMs || 0) / 3600000))}{@render growth(data.hoursGrowth)}</span>
    <span class="kpi-note">{hours}</span>
  </a>
  <div class="kpi">
    <span class="kpi-icon tone-green"><Icon name="users" /></span>
    <span class="kpi-label">{t('dashboard.activeUsersTitle')}</span>
    <span class="kpi-value">{formatNumber(data.currentActiveUsers ?? 0)}{@render growth(data.activeUsersGrowth)}</span>
    <span class="kpi-note">{users}</span>
  </div>
  <div class="kpi" title={direct.hint}>
    <span class="kpi-icon tone-violet"><Icon name="monitor" /></span>
    <span class="kpi-label">{direct.label}</span>
    <span class="kpi-value">{data.directPlayPercent || 0} %</span>
    <span class="kpi-note">{t('dashboard.directPlayDesc')}</span>
  </div>
</div>
