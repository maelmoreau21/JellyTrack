// First connection to a Jellyfin server.
export async function renderSetup(app) {
  const { I18n, API, Router, Toast } = app;
  const main = document.getElementById('app-main');
  main.innerHTML = `
    <div class="setup-container">
      <div class="setup-card">
        <div class="setup-card-header">
          <div class="setup-icon-box">🔌</div>
          <div>
            <h1 style="font-size: 1.4rem; font-weight: 800; margin: 0;">${I18n.t('ui.firstSetup')}</h1>
            <p style="font-size: 0.84rem; color: var(--muted-foreground); margin: 0.3rem 0 0;">${I18n.t('ui.connectYourJellyfinServerToGet')}</p>
          </div>
        </div>

        <div class="setup-card-body">
          <div id="setup-error" style="display:none; padding: 0.65rem 0.85rem; background: rgba(239,68,68,0.1); border: 1px solid rgba(239,68,68,0.3); border-radius: 0.5rem; font-size: 0.82rem; color: #f87171;"></div>

          <form id="form-setup" style="display: flex; flex-direction: column; gap: 1rem;">
            <div class="form-group" style="margin: 0;">
              <label class="form-label">${I18n.t('settings.pluginServerName')}</label>
              <input type="text" class="form-input" id="setup-name" required value="${I18n.t('settings.serverPrimaryLabel')}">
            </div>

            <div class="form-group" style="margin: 0;">
              <label class="form-label">${I18n.t('ui.jellyfinUrl')}</label>
              <input type="url" class="form-input" id="setup-url" required placeholder="http://192.168.1.50:8096">
              <div style="font-size: 0.74rem; color: var(--muted-foreground); margin-top: 0.3rem;">${I18n.t('ui.fullUrlWithThePortE')}</div>
            </div>

            <div class="form-group" style="margin: 0;">
              <label class="form-label">${I18n.t('ui.jellyfinApiKey')}</label>
              <input type="text" class="form-input" id="setup-api-key" required placeholder="${I18n.t('ui.jellyfinDashboardApiKeys')}">
              <div style="font-size: 0.74rem; color: var(--muted-foreground); margin-top: 0.3rem;">${I18n.t('ui.jellyfinDashboardApiKeys').replaceAll('>', '→')}</div>
            </div>
          </form>
        </div>

        <div class="setup-card-footer">
          <button type="button" class="btn btn-primary" id="btn-setup-submit" style="display: flex; align-items: center; gap: 0.4rem;">
            <span id="setup-btn-text">${I18n.t('ui.saveAndSync')}</span>
            <svg style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5"><path d="M5 12h14M12 5l7 7-7 7"/></svg>
          </button>
        </div>
      </div>
    </div>
  `;

  document.getElementById('btn-setup-submit').addEventListener('click', async () => {
    const name = document.getElementById('setup-name').value.trim();
    const url = document.getElementById('setup-url').value.trim();
    const apiKey = document.getElementById('setup-api-key').value.trim();
    const errEl = document.getElementById('setup-error');
    const btn = document.getElementById('btn-setup-submit');
    const btnText = document.getElementById('setup-btn-text');

    if (!name || !url || !apiKey) {
      errEl.textContent = I18n.t('ui.allFieldsAreRequired');
      errEl.style.display = 'block';
      return;
    }

    btn.disabled = true;
    if (btnText) btnText.textContent = I18n.t('ui.connecting');
    errEl.style.display = 'none';

    try {
      await API.postJSON('/api/settings/jellyfin-servers', { name, url, apiKey, isActive: true });
      Toast.success(I18n.t('ui.jellyfinServerConfigured'));
      await API.postJSON('/api/sync', { recentOnly: false });
      Router.navigate('/');
    } catch (err) {
      errEl.textContent = err.message;
      errEl.style.display = 'block';
      btn.disabled = false;
      if (btnText) btnText.textContent = I18n.t('ui.saveAndSync');
    }
  });
}
