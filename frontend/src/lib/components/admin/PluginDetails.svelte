<script lang="ts">
  // Heartbeat history, alert thresholds, refused events and telemetry of the plugin.
  import ActionButton from './ActionButton.svelte';
  import { number, seconds, type Admin } from './context';
  import DataTable from './DataTable.svelte';
  import LineChart from './LineChart.svelte';
  import type { PluginHealth } from './plugin.svelte';
  import type { HeartbeatSample, PluginResponse, Thresholds } from './types';

  let { admin, plugin, data }: { admin: Admin; plugin: PluginHealth; data: PluginResponse } = $props();
  const p = (key: string, fallback?: string) => admin.t('pluginHealth.' + key, undefined, fallback);

  const THRESHOLDS: (keyof Thresholds)[] = ['gapWarningSec', 'gapCriticalSec', 'jitterWarningSec', 'jitterCriticalSec'];

  const samples = $derived(data.heartbeat?.intervalSeries24h || []);
  const failures = $derived(data.recentFailures || []);
  const telemetry = $derived(data.telemetrySettings);
  const metrics = $derived(Object.entries(data.pluginReportedMetrics || {}));
  const live = $derived(metrics.some(([, value]) => typeof value === 'number'));
</script>

{#snippet metric(title: string, value: unknown)}
  <article class="ar-plugin-card"><h3>{title}</h3>{value}</article>
{/snippet}

{#snippet sampleRow(sample: HeartbeatSample)}
  <td>{admin.date(sample.timestamp)}</td><td>{seconds(sample.intervalSec)}</td><td>{seconds(sample.jitterSec)}</td>
{/snippet}

{#snippet failureRow(failure: typeof failures[number])}
  <td>{admin.date(failure.createdAt)}</td><td>{failure.action}</td><td>{failure.ipAddress || '—'}</td>
{/snippet}

<section class="ar-panel">
  <header><h2>{p('heartbeatIntervals24h')}</h2><p>{p('heartbeatIntervals24hDesc')}</p></header>
  {#if samples.length}
    <LineChart
      app={admin.app}
      id="ar-heartbeat-chart"
      labels={samples.map(sample => admin.clock(sample.timestamp))}
      series={[
        { label: p('intervalSeries'), color: 'var(--series-1)', data: samples.map(sample => number(sample.intervalSec)) },
        { label: p('jitterSeries'), color: 'var(--series-2)', data: samples.map(sample => number(sample.jitterSec)) },
      ]}
    />
  {:else}
    <div class="ar-empty">{p('noHeartbeatIntervals')}</div>
  {/if}
  <details>
    <summary>{admin.t('ui.samples')}</summary>
    <DataTable headers={[p('when'), p('p50Interval'), p('p95Jitter')]} rows={samples} row={sampleRow} empty={admin.t('common.noData')} />
  </details>
</section>
<section class="ar-panel">
  <header><h2>{p('alertThresholds')}</h2><p>{admin.t('ui.theseThresholdsAreSavedLocallyInThis')}</p></header>
  <div class="ar-thresholds">
    {#each THRESHOLDS as key (key)}
      {const step = key.startsWith('gap') ? '1' : '.1'}
      <label>{p(key)}<input data-ar-threshold={key} type="number" min={step} {step} value={number(plugin.thresholds[key])} onchange={event => plugin.setThreshold(key, event.currentTarget.value)}></label>
    {/each}
    <ActionButton action="threshold-reset" label={p('resetThresholds')} onclick={() => plugin.resetThresholds()} />
  </div>
</section>
<section class="ar-panel">
  <header><h2>{p('recentIngestFailures')}</h2></header>
  <DataTable headers={[p('when'), 'Action', 'IP']} rows={failures} row={failureRow} empty={p('noRecentFailuresDetected')} />
</section>
<section class="ar-panel">
  <header><h2>{p('pluginReportedMetrics')}</h2><p>{p('pluginReportedMetricsDesc')}</p></header>
  <div class="ar-plugin-metrics">
    {#each metrics.filter(([key]) => key !== 'note') as [key, value] (key)}
      {@render metric(p(key === 'coalescedProgressEvents' ? 'progressCoalesces' : key, key), value ?? 'N/A')}
    {/each}
    {@render metric(p('precisionProfile'), telemetry?.precisionProfile || 'N/A')}
    {@render metric(p('playbackIntervals'), `${seconds(telemetry?.playingIntervalSeconds)} / ${seconds(telemetry?.pausedIntervalSeconds)}`)}
  </div>
  <p class="ar-muted">{p(live ? 'pluginMetricsLive' : 'pluginMetricsUnavailable')}</p>
</section>
