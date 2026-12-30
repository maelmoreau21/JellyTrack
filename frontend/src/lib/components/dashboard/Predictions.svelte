<script lang="ts">
  // Media on the rise and busiest hours expected, below the overview.
  import Icon from './Icon.svelte';
  import { percent } from '../../runtime/styles';
  import { useDashboard } from './context';
  import type { PredictionsData } from './types';

  const { app, t } = useDashboard();
  const signal = app.State.pageController.signal;
  const dayNames = app.Utils.weekdays();
  const CONFIDENT = 70;

  let predictions = $state.raw<PredictionsData>({});
  const trending = $derived((predictions.trendingMedia || []).slice(0, 8));
  const peaks = $derived((predictions.peakPredictions || []).slice(0, 10));
  const highest = $derived(peaks[0]?.predictedSessions || 1);

  export async function load(): Promise<void> {
    try {
      const answer = await app.API.getJSON<PredictionsData>('/api/predictions');
      if (!signal.aborted) predictions = answer;
    } catch { /* The panel is optional. */ }
  }
</script>

<div class="u-mt-1_5" id="dash-predictions-container">
  {#if trending.length || peaks.length}
    <div class="dash-grid-2">
      {#if trending.length}
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title u-flex u-items-center u-gap-0_4"><Icon name="trend" tone="text-amber" /> {t('ui.emergingTrends')}</div>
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
      {/if}
      {#if peaks.length}
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title u-flex u-items-center u-gap-0_4"><Icon name="bolt" tone="text-amber" /> {t('ui.expectedPeakTimes')}</div>
              <div class="card-subtitle">{t('dashboard.peakPredictionsDesc')}</div>
            </div>
          </div>
          <div class="u-flex u-col u-gap-0_6 u-p-0_5-0">
            {#each peaks as peak, index (index)}
              {const confident = $derived(peak.confidence >= CONFIDENT)}
              <div class="u-flex u-items-center u-gap-0_6 u-fs-0_75">
                <span class="u-w-40px u-fw-700 u-muted">{dayNames[peak.dayOfWeek] || '?'}</span>
                <span class="u-w-35px u-muted">{String(peak.hour).padStart(2, '0')}h</span>
                <div class="u-flex-1 u-h-18px u-round-999px u-bg-rgba-148-163-184-0_15 u-overflow-hidden u-relative">
                  <div class="u-h-100pct u-round-999px u-animate-width" style:width={percent(Math.round((peak.predictedSessions / highest) * 100))} style:background={confident ? '#f59e0b' : 'rgba(245, 158, 11, 0.5)'}></div>
                  <span class="u-absolute u-right-8px u-top-1px u-fs-0_68 u-fw-700">~{app.I18n.tn('count.plays', Math.round(peak.predictedSessions))}</span>
                </div>
                <span class="badge {confident ? 'badge-success' : 'badge-info'} u-fs-0_68 u-w-45px u-text-center">{peak.confidence}%</span>
              </div>
            {/each}
          </div>
          <p class="card-footnote">{t('dashboard.predictionBasis')}</p>
        </div>
      {/if}
    </div>
  {/if}
</div>
