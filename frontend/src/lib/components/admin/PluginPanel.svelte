<script lang="ts">
  // State of the Jellyfin plugin. `embedded` leaves out the detailed diagnostics.
  import type { Snippet } from 'svelte';
  import { downloadText } from '../../runtime/download';
  import ActionButton from './ActionButton.svelte';
  import Badge from './Badge.svelte';
  import { bitrate, number, seconds, type Admin, type Tone } from './context';
  import type { PluginHealth } from './plugin.svelte';
  import PluginDetails from './PluginDetails.svelte';
  import type { Transport } from './types';

  let { admin, plugin, embedded = false }: { admin: Admin; plugin: PluginHealth; embedded?: boolean } = $props();
  const p = (key: string) => admin.t('pluginHealth.' + key);

  interface State { label: string; tone: Tone }

  const TRANSPORTS: Record<string, [label: string, tone: Tone]> = {
    'post-quantum': ['transportPostQuantum', 'ar-green'],
    classical: ['transportClassical', 'ar-red'],
    proxy: ['transportProxy', 'ar-amber'],
    plaintext: ['transportPlaintext', 'ar-red'],
  };

  const connection = $derived(plugin.data?.plugin || {});
  const heartbeat = $derived(plugin.data?.heartbeat || {});
  const ingestion = $derived(plugin.data?.ingestion || {});
  const streams = $derived(plugin.data?.streams || {});
  const current = $derived(Boolean(connection.version?.startsWith('2.')));

  function severity(value: number | null | undefined, warning: number, critical: number): State {
    if (value == null) return { label: p('stateUnknown'), tone: '' };
    if (number(value) >= critical) return { label: p('stateCritical'), tone: 'ar-red' };
    if (number(value) >= warning) return { label: p('stateWarning'), tone: 'ar-amber' };
    return { label: p('stateOk'), tone: 'ar-green' };
  }

  function transportState(transport: Transport | null | undefined): State {
    const [label, tone] = TRANSPORTS[transport?.mode ?? ''] ?? ['stateUnknown', '' as Tone];
    return { label: p(label), tone };
  }

  function exportDiagnostic() {
    const name = 'jellytrack_plugin_health_' + new Date().toISOString().slice(0, 10) + '.json';
    downloadText(name, JSON.stringify(plugin.data, null, 2), 'application/json');
  }
</script>

{#snippet card(title: string, lines: Snippet)}
  <article class="ar-plugin-card"><h3>{title}</h3>{@render lines()}</article>
{/snippet}

{#snippet line(label: string, value: string | number | undefined, state?: State)}
  <div class="ar-detail"><span>{label}</span><span>{value} {#if state}<Badge value={state.label} tone={state.tone} />{/if}</span></div>
{/snippet}

{#snippet connectionLines()}
  {@render line(p('status'), '', connection.connected ? { label: p('online'), tone: 'ar-green' } : { label: p('offline'), tone: 'ar-red' })}
  {@render line(p('lastSeen'), admin.date(connection.lastSeen))}
  {@render line(p('server'), connection.serverName || '—')}
  {@render line('Jellyfin', connection.jellyfinVersion || '—')}
  {@render line('Plugin', connection.version || '—', current ? { label: 'v2 OK', tone: 'ar-green' } : { label: p('upgradeRequired'), tone: 'ar-amber' })}
  {@render line(p('schemaVersion'), connection.schemaVersion || '—')}
  {const transport = $derived(transportState(connection.transport))}
  <div class="ar-detail"><span>{p('transport')}</span><span><Badge value={transport.label} tone={transport.tone} />{connection.transport?.group ? ` ${connection.transport.group}` : ''}</span></div>
{/snippet}

{#snippet heartbeatLines()}
  {const { thresholds } = $derived(plugin)}
  {@render line(p('p50Interval'), seconds(heartbeat.intervalP50Sec))}
  {@render line(p('p95Interval'), seconds(heartbeat.intervalP95Sec))}
  {@render line(p('p95Jitter'), seconds(heartbeat.jitterP95Sec), severity(heartbeat.jitterP95Sec, thresholds.jitterWarningSec, thresholds.jitterCriticalSec))}
  {@render line(p('gapNow'), seconds(heartbeat.gapSec), severity(heartbeat.gapSec, thresholds.gapWarningSec, thresholds.gapCriticalSec))}
{/snippet}

{#snippet ingestionLines()}
  {@render line(p('successRate24h'), ingestion.successRate24h == null ? 'N/A' : number(ingestion.successRate24h).toFixed(1) + '%')}
  {@render line(p('failures24h'), ingestion.failureCount24h ?? '—')}
  {@render line(p('unauthorized'), ingestion.unauthorized24h ?? '—')}
  {@render line(p('rateLimited'), ingestion.rateLimited24h ?? '—')}
{/snippet}

{#snippet streamLines()}
  {@render line(p('activeStreams'), streams.active ?? '—')}
  {@render line(p('transcodes'), streams.transcodes ?? '—')}
  {@render line(p('staleStreams'), streams.stale ?? '—')}
  {@render line(p('avgBitrate'), bitrate(streams.avgBitrateKbps))}
{/snippet}

<div class="ar-actions">
  <ActionButton action="plugin-refresh" label={p('refresh')} disabled={plugin.loading} onclick={() => plugin.load()} />
  <ActionButton action="plugin-test" label={p(plugin.action === 'test_connection' ? 'testing' : 'testConnection')} disabled={plugin.loading || Boolean(plugin.action)} onclick={() => plugin.send('test_connection')} />
  <ActionButton action="plugin-heartbeat" label={p(plugin.action === 'force_heartbeat' ? 'sending' : 'forceHeartbeat')} disabled={plugin.loading || Boolean(plugin.action)} onclick={() => plugin.send('force_heartbeat')} />
  {#if !embedded}
    <ActionButton action="plugin-export" label={p('exportDiagnosticJson')} disabled={!plugin.data} onclick={exportDiagnostic} />
  {/if}
</div>
{#if !plugin.data}
  <div class="ar-empty" role={plugin.error ? 'alert' : 'status'}>{plugin.error || admin.t('common.loading')}</div>
{:else}
  {#if plugin.error}<p class="ar-error" role="alert">{plugin.error}</p>{/if}
  <div class="ar-plugin-metrics">
    {@render card(p('connection'), connectionLines)}
    {@render card(p('heartbeatJitter'), heartbeatLines)}
    {@render card(p('ingestionReliability'), ingestionLines)}
    {@render card(p('liveStreamHealth'), streamLines)}
  </div>
  {#if !embedded}<PluginDetails {admin} {plugin} data={plugin.data} />{/if}
{/if}
