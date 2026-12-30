<script lang="ts">
  import { useDashboard } from './context';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData | undefined } = $props();

  const { app, t } = useDashboard();
  const { I18n, Utils: { formatNumber, formatHours } } = app;
</script>

<p class="today-line">
  <strong>{t('dashboard.today')}</strong>
  <span><b id="today-plays-val">{formatNumber(data?.todayPlays || 0)}</b> {I18n.tn('count.playsUnit', data?.todayPlays)}</span>
  <span><b id="today-hours-val">{formatHours(data?.todayHours)}</b> {t('dashboard.watched')}</span>
  <span><b id="today-users-val">{formatNumber(data?.todayActiveUsers || 0)}</b> {I18n.tn('count.activeUsersUnit', data?.todayActiveUsers)}</span>
</p>
