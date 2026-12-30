<script lang="ts">
  // First connection to a Jellyfin server.
  import { untrack } from 'svelte';
  import type { App } from '../runtime/app';

  let { app }: { app: App } = $props();
  const { I18n, API, Router, Toast } = untrack(() => app);
  const t = (key: string) => String(I18n.t(key));

  let name = $state(t('settings.serverPrimaryLabel'));
  let url = $state('');
  let apiKey = $state('');
  let busy = $state(false);
  let error = $state('');

  async function submit() {
    const body = { name: name.trim(), url: url.trim(), apiKey: apiKey.trim(), isActive: true };
    if (!body.name || !body.url || !body.apiKey) {
      error = t('ui.allFieldsAreRequired');
      return;
    }
    busy = true;
    error = '';
    try {
      await API.postJSON('/api/settings/jellyfin-servers', body);
      Toast.success(t('ui.jellyfinServerConfigured'));
      await API.postJSON('/api/sync', { recentOnly: false });
      void Router.navigate('/');
    } catch (reason) {
      error = (reason as Error).message;
      busy = false;
    }
  }
</script>

<div class="setup-container">
  <div class="setup-card">
    <div class="setup-card-header">
      <div class="setup-icon-box">🔌</div>
      <div>
        <h1 class="u-fs-1_4 u-fw-800 u-m-0">{t('ui.firstSetup')}</h1>
        <p class="u-fs-0_84 u-muted u-m-0_3-0-0">{t('ui.connectYourJellyfinServerToGet')}</p>
      </div>
    </div>

    <div class="setup-card-body">
      <div class="u-p-0_65-0_85 u-bg-rgba-239-68-68-0_1 u-border-1px-solid-rgba-239-68-68-0_3 u-round-0_5 u-fs-0_82 u-c-f87171" id="setup-error" hidden={!error}>{error}</div>

      <form class="u-flex u-col u-gap-1" id="form-setup">
        <div class="form-group u-m-0">
          <label class="form-label" for="setup-name">{t('settings.pluginServerName')}</label>
          <input type="text" class="form-input" id="setup-name" required bind:value={name}>
        </div>

        <div class="form-group u-m-0">
          <label class="form-label" for="setup-url">{t('ui.jellyfinUrl')}</label>
          <input type="url" class="form-input" id="setup-url" required placeholder="http://192.168.1.50:8096" bind:value={url}>
          <div class="u-fs-0_74 u-muted u-mt-0_3">{t('ui.fullUrlWithThePortE')}</div>
        </div>

        <div class="form-group u-m-0">
          <label class="form-label" for="setup-api-key">{t('ui.jellyfinApiKey')}</label>
          <input type="text" class="form-input" id="setup-api-key" required placeholder={t('ui.jellyfinDashboardApiKeys')} bind:value={apiKey}>
          <div class="u-fs-0_74 u-muted u-mt-0_3">{t('ui.jellyfinDashboardApiKeys').replaceAll('>', '→')}</div>
        </div>
      </form>
    </div>

    <div class="setup-card-footer">
      <button type="button" class="btn btn-primary u-flex u-items-center u-gap-0_4" id="btn-setup-submit" disabled={busy} onclick={submit}>
        <span id="setup-btn-text">{busy ? t('ui.connecting') : t('ui.saveAndSync')}</span>
        <svg class="u-w-14px u-h-14px" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5"><path d="M5 12h14M12 5l7 7-7 7"/></svg>
      </button>
    </div>
  </div>
</div>
