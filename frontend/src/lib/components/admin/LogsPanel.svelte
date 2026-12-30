<script lang="ts">
  // Activity of the server tasks over the last two weeks.
  import Badge from './Badge.svelte';
  import { number, type Admin } from './context';
  import { glyph } from './icons';
  import LineChart from './LineChart.svelte';
  import MetricCard from './MetricCard.svelte';
  import type { HealthResponse } from './types';

  let { admin, health, monitorStatus, closures, onclosures, chart }: {
    admin: Admin;
    health: HealthResponse;
    monitorStatus: string;
    /** Number of recent closures shown. */
    closures: number;
    onclosures: (count: number) => void;
    /** Only the health address itself draws the chart. */
    chart: boolean;
  } = $props();
  const d = (key: string) => admin.t('dashboard.' + key);

  const SOURCES: Record<string, string> = { monitor: 'trackingSource', sync: 'sync', backup: 'backup' };
  const sourceName = (source = '') => SOURCES[source] ? d(SOURCES[source]) : source;

  const SERIES = [
    ['cleanupOps', 'var(--series-3)'],
    ['monitorErrors', 'var(--series-1)'],
    ['syncErrors', 'var(--series-4)'],
    ['backupErrors', 'var(--series-8)'],
  ] as const;

  const timeline = $derived(health.anomalyTimeline || []);
  const hasAnomaly = $derived(timeline.some(day => SERIES.some(([key]) => number(day[key]) > 0)));
</script>

<div class="ar-metrics ar-two">
  <MetricCard title={d('monitor')} value={monitorStatus} help="{d('lastPoll')} : {admin.date(health.status?.monitor?.lastPollAt)}" />
  <MetricCard title={d('openPlaybackOrphans')} value={health.counts?.openPlaybackOrphans ?? 0} help={d('playbackHistoryNote')} tone="ar-amber" />
</div>
<section class="ar-panel">
  <header><h2>{d('anomalyChartsTitle')}</h2><p>{d('anomalyChartsDesc')}</p></header>
  {#if !hasAnomaly}
    <div class="ar-empty ar-green">{@html glyph('shield')}<h3>{d('noAnomalyTitle')}</h3></div>
  {:else if chart}
    <LineChart
      app={admin.app}
      id="ar-anomaly-chart"
      wholeNumbers
      labels={timeline.map(day => day.day)}
      series={SERIES.map(([key, color]) => ({ label: d(key), color, data: timeline.map(day => number(day[key])) }))}
    />
  {:else}
    <div class="ar-chart"><canvas id="ar-anomaly-chart"></canvas></div>
  {/if}
</section>
<div class="ar-log-grid">
  <section class="ar-panel">
    <header><h2>{d('orphanPlaybacksTitle')}</h2><p>{d('orphanPlaybacksDesc')}</p></header>
    <div class="ar-event-list">
      {#each health.orphanPlaybacks || [] as playback}
        <article class="ar-event">
          <strong>{playback.mediaTitle}</strong>
          <p>{playback.username} · {playback.library}</p>
          <small>{admin.date(playback.startedAt)} · {admin.app.Utils.formatSeconds(number(playback.durationWatched))}</small>
        </article>
      {:else}
        <p class="ar-muted">{d('noOrphanPlaybacks')}</p>
      {/each}
    </div>
  </section>
  <section class="ar-panel">
    <header>
      <h2>{d('recentClosuresTitle')}</h2>
      <p>{d('recentClosuresDesc')}</p>
      <label>{d('show')} <select data-ar-field="closures" onchange={event => onclosures(Number(event.currentTarget.value))}>
        {#each [5, 10, 20] as count (count)}
          <option value={count} selected={closures === count}>{count}</option>
        {/each}
      </select></label>
    </header>
    <div class="ar-event-list">
      {#each (health.recentEvents || []).slice(0, closures) as event}
        <article class="ar-event">
          {@html glyph(event.source === 'backup' ? 'database' : event.source === 'sync' ? 'compare' : 'activity')}
          <strong>{event.message}</strong>
          <p><Badge value={sourceName(event.source)} /> {event.kind}</p>
          {#if event.details}
            <details><summary>{admin.t('common.details')}</summary><pre>{JSON.stringify(event.details, null, 2)}</pre></details>
          {/if}
          <small>{admin.date(event.createdAt)}</small>
        </article>
      {:else}
        <p class="ar-muted">{d('noRecentClosures')}</p>
      {/each}
    </div>
  </section>
  <section class="ar-panel">
    <header><h2>{d('excludedLibraries')}</h2></header>
    <div class="ar-actions">
      {#each health.excludedLibraries || [] as library}
        <Badge value={library} tone="ar-red" />
      {:else}
        <p class="ar-muted">{d('noExcludedLibraries')}</p>
      {/each}
    </div>
  </section>
</div>
