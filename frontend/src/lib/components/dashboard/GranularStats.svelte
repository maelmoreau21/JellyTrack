<script lang="ts">
  // Plays and viewing time by day, hour and library, attendance and abandoned titles.
  import Chart from '../Chart.svelte';
  import AttendanceCard from './AttendanceCard.svelte';
  import CardHeader from './CardHeader.svelte';
  import ChartCard from './ChartCard.svelte';
  import { granularCharts } from './analytics-charts';
  import { percent } from '../../runtime/styles';
  import { useDashboard } from './context';
  import type { AbandonedMedia, DeepData, GranularData } from './types';

  let { data, deep }: { data: GranularData; deep: DeepData } = $props();

  const context = useDashboard();
  const { app, t } = context;
  const charts = $derived(granularCharts(context, data, deep));

  const mediaLink = (media: AbandonedMedia) => media.mediaId
    ? `/media/${encodeURIComponent(media.mediaId)}`
    : `/media?q=${encodeURIComponent(String(media.fullTitle || media.title))}`;
  const watched = (media: AbandonedMedia) => Math.max(0, Math.min(100, media.completion || 0));
</script>

<div class="dash-grid-2">
  <ChartCard id="chart-plays-per-day" title={t('granular.playsPerDay')} subtitle={t('granular.playsPerDayDesc')} height={280} draw={charts.playsPerDay} />
  <ChartCard id="chart-duration-per-day" title={t('granular.durationPerDay')} subtitle={t('granular.durationPerDayDesc')} height={280} draw={charts.durationPerDay} />
</div>
<div class="dash-grid-2">
  <ChartCard id="chart-plays-by-lib" title={t('granular.playsByLibTitle')} subtitle={t('granular.playsByLibDesc')} height={280} draw={charts.playsByLibrary} />
  <ChartCard id="chart-duration-by-lib" title={t('granular.durationByLibTitle')} subtitle={t('granular.durationByLibDesc')} height={280} draw={charts.durationByLibrary} />
</div>
<div class="dash-grid-2">
  <ChartCard id="chart-plays-hourly-avg" title={t('granular.playsHourlyAvg')} subtitle={t('granular.playsHourlyAvgDesc')} height={280} draw={charts.playsByHour} />
  <ChartCard id="chart-duration-hourly-avg" title={t('granular.durationHourlyAvg')} subtitle={t('granular.durationHourlyAvgDesc')} height={280} draw={charts.durationByHour} />
</div>
<div class="dash-grid-2">
  <AttendanceCard cells={data.heatmapData || []} />
  <ChartCard id="chart-avg-completion-lib" title={t('granular.avgCompletionByLib')} subtitle={t('granular.avgCompletionByLibDesc')} height={260} draw={charts.completionByLibrary} />
</div>
<div class="dash-grid-2">
  <div class="card">
    <CardHeader title={t('granular.abandonSegments')} subtitle={t('granular.abandonSegmentsDesc')} />
    <div class="u-p-1_25 u-flex u-col u-gap-0_9">
      <div class="chart-wrap u-h-300px"><Chart {app} id="chart-abandon-segments" draw={charts.abandonment} /></div>
    </div>
  </div>
  <div class="card">
    <CardHeader title={t('granular.worstCompletion')} subtitle={t('granular.worstCompletionDesc')} />
    <div class="ranking-list u-p-0_5-1-1">
      {#each data.topAbandoned || [] as media, index (index)}
        <a href={mediaLink(media)} class="ranking-item" data-link>
          <span class="ranking-badge u-bg-rgba-239-68-68-0_15 u-c-ef4444">#{index + 1}</span>
          <div class="ranking-name">
            <span class="u-fw-700" title={media.fullTitle || media.title || ''}>{media.title}</span>
            <div class="u-fs-0_72 u-muted">{t('ui.countAbandonedPercentWatched', { count: media.count || 0, percent: media.completion || 0 })}</div>
          </div>
          <span class="badge badge-danger u-fs-0_72">{media.completion || 0}%</span>
          <div class="historical-completion-track"><span style:width={percent(watched(media))}></span></div>
        </a>
      {:else}
        <div class="text-muted-foreground text-sm u-p-1">{t('ui.noEarlyStopRecorded')}</div>
      {/each}
    </div>
  </div>
</div>
<div class="dash-grid-2">
  <ChartCard id="chart-audio-breakdown" title={t('granular.audioBreakdown')} subtitle={t('granular.audioBreakdownDesc')} height={260} draw={charts.audio} />
  <ChartCard id="chart-subtitles-breakdown" title={t('granular.subtitles')} subtitle={t('granular.subtitlesDesc')} height={260} draw={charts.subtitles} />
</div>
