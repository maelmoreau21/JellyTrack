<script lang="ts">
  // Busiest hours expected, from the last weeks.
  import { percent } from '../../runtime/styles';
  import { useDashboard } from './context';
  import type { PredictionsData } from './types';

  let { predicted }: { predicted: NonNullable<PredictionsData['peakPredictions']> } = $props();

  const { app, t } = useDashboard();
  const dayNames = app.Utils.weekdays();
  const CONFIDENT = 70;
  const peaks = $derived(predicted.slice(0, 10));
  const highest = $derived(peaks[0]?.predictedSessions || 1);
</script>

<div class="card">
  <div class="card-header">
    <div class="card-title-group">
      <div class="card-title u-flex u-items-center u-gap-0_4">{t('ui.expectedPeakTimes')}</div>
      <div class="card-subtitle">{t('dashboard.peakPredictionsDesc')}</div>
    </div>
  </div>
  <div class="u-flex u-col u-gap-0_6 u-p-0_5-0">
    {#each peaks as peak, index (index)}
      {const confident = $derived(peak.confidence >= CONFIDENT)}
      <div class="u-flex u-items-center u-gap-0_6 u-fs-0_75">
        <span class="u-w-40px u-fw-700 u-muted">{dayNames[peak.dayOfWeek] || '?'}</span>
        <span class="u-w-35px u-muted">{String(peak.hour).padStart(2, '0')}h</span>
        <div class="u-flex-1 u-h-10px u-round-999px u-bg-rgba-148-163-184-0_15 u-overflow-hidden">
          <div class="u-h-100pct u-round-999px u-animate-width" style:width={percent(Math.round((peak.predictedSessions / highest) * 100))} style:background="var(--series-1)" style:opacity={confident ? 1 : 0.45}></div>
        </div>
        <span class="peak-plays">~{app.I18n.tn('count.plays', Math.round(peak.predictedSessions))}</span>
        <span class="badge {confident ? 'badge-success' : 'badge-info'} u-fs-0_68 u-w-45px u-text-center">{peak.confidence}%</span>
      </div>
    {/each}
  </div>
  <p class="card-footnote">{t('dashboard.predictionBasis')}</p>
</div>
