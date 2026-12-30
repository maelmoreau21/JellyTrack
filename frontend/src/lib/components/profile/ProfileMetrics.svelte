<script lang="ts">
  import type { App } from '../../runtime/app';
  import ProfileIcon, { type ProfileIconName } from './ProfileIcon.svelte';
  import type { ProfileStats } from './types';

  interface Metric {
    name: string;
    value: string;
    caption: string;
    icon: ProfileIconName;
    size?: 'small' | 'medium';
  }

  let { app, stats }: { app: App; stats: ProfileStats } = $props();

  const t = (key: string, params?: Record<string, string | number>) => String(app.I18n.t(key, params));
  const p = (key: string, params?: Record<string, string | number>) => t('userProfile.' + key, params);
  const number = (value: unknown) => app.Utils.formatNumber(Number(value) || 0);
  const dayNames = p('dayNames').split(',');

  const FORMATS: Record<string, string> = {
    Movie: t('common.movie'), Episode: t('common.episode'), Audio: t('common.track'), Track: t('common.track'), Book: t('common.book'),
  };

  const genres = $derived(Array.isArray(stats.topGenres)
    ? stats.topGenres.map(genre => typeof genre === 'object' ? genre.name : genre).join(', ')
    : stats.topGenres);
  const peak = $derived(stats.peakDay == null ? '—' : `${dayNames[stats.peakDay] || stats.peakDay} · ${stats.peakHour || 0}h`);
  const unique = $derived((stats.uniqueMovies || 0) + (stats.uniqueEpisodes || 0) + (stats.uniqueAudio || 0));

  const metrics = $derived<Metric[]>([
    { name: 'playTime', value: app.Utils.formatHours(stats.totalHours), caption: p('cumulTotal'), icon: 'clock' },
    { name: 'plays', value: number(stats.sessionsCount), caption: p('avgPerSession', { min: stats.avgSessionMinutes || 0 }), icon: 'hash' },
    { name: 'topGenres', value: genres || '—', caption: p('mainPreferences'), icon: 'play', size: 'small' },
    { name: 'completionRate', value: number(Math.round(stats.averageCompletion || 0)) + '%', caption: p('avgCompletion'), icon: 'percent' },
    { name: 'peakActivity', value: peak, caption: p('mostActiveTime'), icon: 'zap', size: 'small' },
    { name: 'bestStreak', value: app.I18n.tn('count.days', stats.bestStreak), caption: p('consecutiveDays'), icon: 'calendar' },
    { name: 'uniqueContent', value: number(unique), caption: [app.I18n.tn('count.movies', stats.uniqueMovies), app.I18n.tn('count.episodes', stats.uniqueEpisodes), app.I18n.tn('count.tracks', stats.uniqueAudio)].join(' · '), icon: 'layers', size: 'small' },
    { name: 'favFormat', value: FORMATS[stats.favoriteFormat || ''] || stats.favoriteFormat || '—', caption: p('mainMediaType'), icon: 'film', size: 'medium' },
    ...(stats.mostWatched ? [{
      name: 'mostWatched', value: stats.mostWatched.title || '—', caption: `${app.I18n.tn('count.plays', stats.mostWatched.sessionsCount)} · ${app.Utils.formatHours(stats.mostWatched.minutes / 60)}`, icon: 'trophy', size: 'small',
    } satisfies Metric] : []),
    { name: 'favClient', value: stats.favoriteClient || '—', caption: p('mostUsedApp'), icon: 'monitor', size: 'medium' },
    { name: 'favDevice', value: stats.favoriteDevice || '—', caption: p('mostUsedPlatform'), icon: 'phone', size: 'medium' },
  ]);
</script>

<section class="profile-metrics" aria-label={p('plays')}>
  {#each metrics as metric (metric.name)}
    <article class={['profile-card profile-metric', metric.name === 'mostWatched' && 'profile-metric-wide']}>
      <div class="profile-metric-heading">
        <h3>{p(metric.name)}</h3>
        <span><ProfileIcon name={metric.icon} /></span>
      </div>
      <div class={['profile-metric-value', metric.size && `profile-metric-${metric.size}`]} title={metric.value}>{metric.value}</div>
      <p class="profile-caption">{metric.caption}</p>
      {#if metric.name === 'playTime' && stats.lastActive}
        <p class="profile-last-active">{t('users.colLastActive')}: {app.Utils.formatDateTime(stats.lastActive)}</p>
      {/if}
    </article>
  {/each}
</section>
