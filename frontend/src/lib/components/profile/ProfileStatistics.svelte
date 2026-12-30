<script lang="ts">
  // Charts shown once the user has played something.
  import type { App } from '../../runtime/app';
  import CompletionChart from './CompletionChart.svelte';
  import DayChart from './DayChart.svelte';
  import GenresChart from './GenresChart.svelte';
  import HourChart from './HourChart.svelte';
  import ProfileCard from './ProfileCard.svelte';
  import { playMethod } from '../playback/method';
  import type { ProfileCharts } from './types';

  let { app, charts }: { app: App; charts: ProfileCharts } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const direct = $derived(playMethod(t, 'DirectPlay'));
</script>

<section class="profile-stats-charts">
  <div class="profile-chart-row">
    <ProfileCard title={t('dashboard.dayOfWeekActivity')} description={t('dashboard.dayOfWeekActivityDesc')}>
      <DayChart {app} days={charts.dayOfWeek || []} />
    </ProfileCard>
    <ProfileCard title={t('dashboard.completionRate')} description={t('dashboard.completionRateDesc')}>
      <CompletionChart {app} completion={charts.completion || []} />
    </ProfileCard>
    <ProfileCard title={t('dashboard.hourlyActivity')} description={t('dashboard.hourlyActivityDesc')} class="profile-hour-card">
      <HourChart {app} hours={charts.hours || []} />
    </ProfileCard>
  </div>
  <div class="profile-secondary-row">
    <ProfileCard title={t('ui.favoriteGenres')} description={t('ui.genresThisUserWatchesMost')}>
      <GenresChart {app} genres={charts.genres || []} />
    </ProfileCard>
    <ProfileCard title={t('ui.technicalDetails')} description={t('ui.playbackFiguresAndFavoriteDevicesOf')}>
      <div class="profile-technical">
        <div class="profile-technical-box">
          <p>{t('ui.mostUsedDeviceOrClient')}</p>
          <strong class="profile-cyan">{charts.favoriteClient || t('ui.none')}</strong>
        </div>
        <div class="profile-technical-row">
          <div class="profile-technical-box" title={direct.hint}>
            <p>{direct.label}</p>
            <strong class="profile-violet">{app.Utils.formatNumber(Math.round(charts.directPlayRatio || 0))}%</strong>
          </div>
          <div class="profile-technical-box">
            <p>{t('ui.averageBitrate')}</p>
            <strong class="profile-emerald">{charts.averageBitrateKbps ? app.Utils.formatNumber(Math.round(charts.averageBitrateKbps / 100) / 10) + ' Mbps' : '—'}</strong>
          </div>
        </div>
      </div>
    </ProfileCard>
  </div>
</section>
