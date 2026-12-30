<script lang="ts">
  // Playback anomalies and a summary of the plugin.
  import Badge from './Badge.svelte';
  import type { Admin } from './context';
  import { glyph } from './icons';
  import type { PluginHealth } from './plugin.svelte';
  import PluginPanel from './PluginPanel.svelte';
  import type { SecurityAlert } from './types';

  let { admin, alerts, plugin }: { admin: Admin; alerts: SecurityAlert[]; plugin: PluginHealth } = $props();
  const t = $derived(admin.t);

  /** Title and explanation in the reader's language; the server's own French words for any other alert. */
  function wording({ type, title, description, metadata = {} }: SecurityAlert) {
    if (type === 'account_sharing' && metadata.addresses) {
      return [
        admin.tn('count.connectionsIn24h', metadata.ipCount ?? 0, { name: metadata.username ?? '' }),
        t('ui.connectionAddresses', { addresses: metadata.addresses.join(', ') }),
      ];
    }
    if (type === 'corrupted_media' && metadata.title) {
      return [t('ui.mediaToCheck', { title: metadata.title }), admin.tn('count.stoppedEarly', metadata.userCount ?? 0)];
    }
    return [title, description];
  }
</script>

<section class="ar-panel">
  <header>
    <h2>{t('ui.securityAnomaliesAccountSharing')}</h2>
    {#if alerts.length}
      <Badge value={admin.tn('count.alerts', alerts.length)} tone="ar-amber" />
    {:else}
      <Badge value={t('dashboard.anomalyDetectedNone')} tone="ar-green" />
    {/if}
    {#if alerts.some(alert => alert.type === 'account_sharing')}<p>{t('ui.connectionsToCheckHelp')}</p>{/if}
  </header>
  {#if alerts.length}
    <div class="ar-alert-grid">
      {#each alerts as alert}
        {const [title, description] = $derived(wording(alert))}
        <article class="ar-alert {alert.severity === 'critical' ? 'ar-red' : 'ar-amber'}">
          {@html glyph(alert.type === 'account_sharing' ? 'users' : 'warning')}
          <h3>{title}</h3>
          <p>{description}</p>
          <small>{admin.clock(alert.timestamp)}</small>
        </article>
      {/each}
    </div>
  {:else}
    <div class="ar-empty ar-green">{@html glyph('shield')}<h3>{t('ui.allPlaybackSessionsNormal')}</h3><p>{t('ui.noSuspiciousBehaviorAccountSharingFileCrashes')}</p></div>
  {/if}
</section>
<section class="ar-section">
  <h2>{@html glyph('activity')}{t('ui.jellyfinPluginHealth')}</h2>
  <PluginPanel {admin} {plugin} embedded />
</section>
