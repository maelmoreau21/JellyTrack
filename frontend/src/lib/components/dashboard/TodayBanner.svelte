<script lang="ts">
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData | undefined } = $props();

  const { app, t } = useDashboard();
  const { I18n, Utils: { formatNumber, formatHours } } = app;
</script>

<div class="dashboard-banner">
  <div class="banner-title-group">
    <Icon name="calendar" />
    <span>{t('dashboard.today')}</span>
  </div>
  <div class="banner-metrics-group">
    <div class="banner-metric-item">
      <Icon name="play" tone="text-blue" />
      <span class="banner-metric-val metric-glow-blue" id="today-plays-val">{formatNumber(data?.todayPlays || 0)}</span>
      <span class="banner-metric-label">{I18n.tn('count.playsUnit', data?.todayPlays)}</span>
    </div>
    <div class="banner-metric-item">
      <Icon name="clock" tone="text-amber" />
      <span class="banner-metric-val metric-glow-amber" id="today-hours-val">{formatHours(data?.todayHours)}</span>
      <span class="banner-metric-label">{t('dashboard.watched')}</span>
    </div>
    <div class="banner-metric-item">
      <Icon name="users" tone="text-emerald" />
      <span class="banner-metric-val metric-glow-emerald" id="today-users-val">{formatNumber(data?.todayActiveUsers || 0)}</span>
      <span class="banner-metric-label">{I18n.tn('count.activeUsersUnit', data?.todayActiveUsers)}</span>
    </div>
  </div>
</div>
