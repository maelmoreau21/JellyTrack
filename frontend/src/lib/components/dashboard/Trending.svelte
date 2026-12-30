<script lang="ts">
  // Media on the rise, below the overview.
  import { useDashboard } from './context';
  import type { PredictionsData } from './types';

  let { media: rising }: { media: NonNullable<PredictionsData['trendingMedia']> } = $props();

  const { app, t } = useDashboard();
  const trending = $derived(rising.slice(0, 5));
</script>

<div class="card">
  <div class="card-header">
    <div class="card-title-group">
      <div class="card-title u-flex u-items-center u-gap-0_4">{t('ui.emergingTrends')}</div>
      <div class="card-subtitle">{t('dashboard.trendingMediaDesc')}</div>
    </div>
  </div>
  <div class="ranking-list">
    {#each trending as media, index (index)}
      <a href="/media/{encodeURIComponent(media.id || media.mediaId || media.jellyfinMediaId || '')}?serverId={encodeURIComponent(media.serverId || '')}" data-link class="ranking-item">
        <span class="ranking-badge">#{index + 1}</span>
        <div class="ranking-name">
          <span class="u-fw-700">{media.title}</span>
          <div class="u-fs-0_72 u-muted">{media.mediaSubtitle ? `${media.mediaSubtitle} · ` : ''}{app.I18n.tn('count.playsThisWeek', media.currentWeekPlays)}</div>
        </div>
        <span class="badge {media.growthPercent > 0 ? 'badge-success' : 'badge-info'} u-fs-0_72">{media.growthPercent > 0 ? `+${Math.round(media.growthPercent * 10) / 10}%` : t('ui.new')}</span>
      </a>
    {/each}
  </div>
</div>
