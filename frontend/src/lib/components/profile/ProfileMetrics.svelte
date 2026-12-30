<script lang="ts">
  import type { App } from '../../runtime/app';
  import ProfileIcon, { type ProfileIconName } from './ProfileIcon.svelte';
  import type { ProfileStats } from './types';

  interface Metric {
    name: string;
    value: string;
    caption: string;
    color: string;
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
    { name: 'playTime', value: app.Utils.formatHours(stats.totalHours), caption: p('cumulTotal'), color: '#f97316', icon: 'clock' },
    { name: 'plays', value: number(stats.sessionsCount), caption: p('avgPerSession', { min: stats.avgSessionMinutes || 0 }), color: '#10b981', icon: 'hash' },
    { name: 'topGenres', value: genres || '—', caption: p('mainPreferences'), color: '#ec4899', icon: 'play', size: 'small' },
    { name: 'completionRate', value: number(Math.round(stats.averageCompletion || 0)) + '%', caption: p('avgCompletion'), color: '#06b6d4', icon: 'percent' },
    { name: 'peakActivity', value: peak, caption: p('mostActiveTime'), color: '#eab308', icon: 'zap', size: 'small' },
    { name: 'bestStreak', value: app.I18n.tn('count.days', stats.bestStreak), caption: p('consecutiveDays'), color: '#ef4444', icon: 'calendar' },
    { name: 'uniqueContent', value: number(unique), caption: `🎬 ${number(stats.uniqueMovies)} · 📺 ${number(stats.uniqueEpisodes)} · 🎵 ${number(stats.uniqueAudio)}`, color: '#14b8a6', icon: 'layers', size: 'small' },
    { name: 'favFormat', value: FORMATS[stats.favoriteFormat || ''] || stats.favoriteFormat || '—', caption: p('mainMediaType'), color: '#6366f1', icon: 'film', size: 'medium' },
    ...(stats.mostWatched ? [{
      name: 'mostWatched', value: stats.mostWatched.title || '—', caption: `${app.I18n.tn('count.plays', stats.mostWatched.sessionsCount)} · ${app.Utils.formatHours(stats.mostWatched.minutes / 60)}`,
      color: '#f59e0b', icon: 'trophy', size: 'small',
    } satisfies Metric] : []),
    { name: 'favClient', value: stats.favoriteClient || '—', caption: p('mostUsedApp'), color: '#3b82f6', icon: 'monitor', size: 'medium' },
    { name: 'favDevice', value: stats.favoriteDevice || '—', caption: p('mostUsedPlatform'), color: '#a855f7', icon: 'phone', size: 'medium' },
  ]);
</script>

<section class="profile-metrics" aria-label={p('plays')}>
  {#each metrics as metric (metric.name)}
    <article class={['profile-card profile-metric', metric.name === 'mostWatched' && 'profile-metric-wide']}>
      <div class="profile-metric-heading">
        <h3>{p(metric.name)}</h3>
        <span style:color={metric.color}><ProfileIcon name={metric.icon} /></span>
      </div>
      <div class={['profile-metric-value', metric.size && `profile-metric-${metric.size}`]} title={metric.value}>{metric.value}</div>
      <p class="profile-caption">{metric.caption}</p>
      {#if metric.name === 'playTime' && stats.lastActive}
        <p class="profile-last-active">{t('users.colLastActive')}: {app.Utils.formatDateTime(stats.lastActive)}</p>
      {/if}
    </article>
  {/each}
</section>
