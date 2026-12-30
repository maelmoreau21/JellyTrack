<script lang="ts">
  // Title, servers and state of the service above the health tabs.
  import type { Admin } from './context';
  import DataTable from './DataTable.svelte';
  import MetricCard from './MetricCard.svelte';
  import PageHeader from './PageHeader.svelte';
  import type { HealthResponse, HealthServer } from './types';

  let { admin, health, monitorStatus }: {
    admin: Admin;
    health: HealthResponse;
    monitorStatus: string;
  } = $props();
  const { t, tn } = $derived(admin);

  const STATUSES: Record<string, string> = { online: 'pluginHealth.online', offline: 'pluginHealth.offline' };

  const alerts = $derived(health.securityAlerts || []);
  const critical = $derived(alerts.some(alert => alert.severity === 'critical'));
  const onlyConnections = $derived(alerts.every(alert => alert.type === 'account_sharing'));
  const servers = $derived(health.servers || []);
  /** Not the same as a server that never answered. */
  const unchecked = (server: HealthServer) => !STATUSES[server.status ?? ''] && !server.lastConnectedAt;
</script>

{#snippet serverRow(server: HealthServer)}
  <td>{server.name}</td>
  <td>{t(!server.isActive ? 'settings.disabled' : STATUSES[server.status ?? ''] || (unchecked(server) ? 'ui.notCheckedYet' : 'common.unknown'))}</td>
  <td>{server.latencyMs == null ? '—' : server.latencyMs + ' ms'}</td>
  <td>{unchecked(server) ? '—' : admin.date(server.lastConnectedAt)}</td>
{/snippet}

<PageHeader title={t('ui.serverHealthHygiene')} help={t('ui.systemDiagnosticsAnomalyDetectionAndStorageOptimization')} icon="health" />
{#if servers.length >= 2}
  <section class="ar-panel">
    <h2>{t('ui.jellyfinServers')}</h2>
    <DataTable headers={[t('ui.server'), t('ui.status'), t('ui.latency'), t('ui.lastConnection')]} rows={servers} row={serverRow} />
  </section>
{/if}
<div class="ar-metrics ar-two">
  <MetricCard
    title={t('settings.authSecurity')}
    value={alerts.length ? tn('count.alerts', alerts.length) : t('ui.healthy')}
    help={t(!alerts.length ? 'ui.noActiveThreats' : onlyConnections ? 'ui.connectionsToCheck' : 'ui.pointsToCheck')}
    tone={critical ? 'ar-red' : alerts.length ? 'ar-amber' : 'ar-green'}
    icon="shield"
  />
  <MetricCard title={t('ui.monitorStatus')} value={monitorStatus} help={tn('count.unclosedPlays', health.counts?.openPlaybackOrphans)} />
</div>
