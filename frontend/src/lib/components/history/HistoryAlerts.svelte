<script lang="ts">
  // Unusual activity of the last 24 hours. The box stays hidden when there is none.
  import { icon, type App } from '../../runtime/app';
  import Badge from '../playback/Badge.svelte';
  import type { Alerts } from './history-model.svelte';

  let { app, alerts, t, onaddress }: { app: App; alerts: Alerts | null; t: (key: string) => string; onaddress: (address: string) => void } = $props();
</script>

<div id="history-smart-alerts" hidden={!alerts?.newCountries && !alerts?.addresses.length}>
  {#key alerts}
    {#if alerts}
      <h3>{@html icon('shieldAlert')} {t('logs.smartAlertsTitle')}</h3>
      <p>{t('logs.smartAlertsWindow')}</p>
      <div class="history-chips">
        {#if alerts.newCountries}
          <Badge text="{alerts.newCountries} {t('logs.smartNewCountryLabel')}" kind="badge-warning" />
        {/if}
        {#each alerts.addresses as address}
          <button
            type="button"
            class="btn btn-secondary btn-sm"
            data-ip={address.ipAddress}
            onclick={() => onaddress(address.ipAddress)}
          >{address.ipAddress} ({app.I18n.tn('count.attemptsPerDay', address.attempts)}) · {t('common.filter')}</button>
        {/each}
      </div>
    {/if}
  {/key}
</div>
