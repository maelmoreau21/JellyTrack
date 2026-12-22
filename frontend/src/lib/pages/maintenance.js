// Occasional database maintenance started by an administrator.
export async function renderMaintenance(app) {
  const { Utils, I18n, API, Toast, Modal } = app;
  const t = (key, params) => I18n.t(key, params);
  const escape = Utils.escapeHtml;
  const main = document.getElementById('app-main');
  const card = (icon, title, text, content) => `
    <div class="card" style="margin-bottom:1rem;">
      <div class="card-header"><div class="card-title">${icon} ${title}</div></div>
      <p class="text-muted-foreground text-sm" style="margin-bottom:1rem;">${text}</p>
      ${content}
    </div>`;
  const button = (id, label) => `<button type="button" class="btn btn-secondary btn-sm" id="${id}">${label}</button>`;
  main.innerHTML = `
    <div class="page-header"><div>
      <h1 class="page-title">${t('ui.databaseMaintenance')}</h1>
      <p class="page-subtitle">${t('ui.occasionalToolsSafeForCompletedPlays')}</p>
    </div></div>
    ${card('🧹', t('ui.orphanedSessions'), t('ui.closesPlaysLeftOpenAfterA'), button('btn-fix-orphans', t('ui.closeOrphanedSessions')))}
    ${card('👥', t('ui.duplicateUsers'), t('ui.findsAccountsWithTheSameName'), '<div id="duplicates-list">' + button('btn-check-duplicates', t('ui.findDuplicates')) + '</div>')}
    ${card('⏱️', t('ui.fragmentedPlays'), t('ui.joinsThePartsOfOneViewing'), button('btn-consolidate', t('ui.joinPlays')))}
  `;

  // One request at a time: the button stays disabled until the server answers.
  const onClick = (id, operation) => document.getElementById(id)?.addEventListener('click', async ({ currentTarget }) => {
    currentTarget.disabled = true;
    try { await operation(); } catch (error) { Toast.error(error.message); }
    currentTarget.disabled = false;
  });

  onClick('btn-fix-orphans', async () => {
    await API.postJSON('/api/admin/integrity-cleanup', {});
    Toast.success(t('ui.done'));
  });
  onClick('btn-consolidate', async () => {
    await API.postJSON('/api/admin/consolidate-history', { mergeWindowMinutes: 30 });
    Toast.success(t('ui.done'));
  });

  const list = document.getElementById('duplicates-list');
  const showDuplicates = async () => {
    const groups = (await API.getJSON('/api/admin/users/duplicates')).duplicates || [];
    if (!groups.length) {
      list.textContent = t('ui.noDuplicateUser');
      return;
    }
    list.innerHTML = groups.map((group, index) => `
      <p style="display:flex; align-items:center; justify-content:space-between; gap:1rem; margin-bottom:0.5rem;">
        <span><b>${escape(group.username)}</b> · ${escape(group.users[0].serverName)} · ${t('ui.countAccounts', { count: group.count })}</span>
        <button type="button" class="btn btn-secondary btn-sm" data-merge="${index}">${t('ui.merge')}</button>
      </p>`).join('');
    list.querySelectorAll('[data-merge]').forEach(element => element.addEventListener('click', () => {
      const group = groups[Number(element.dataset.merge)];
      Modal.showAction({
        title: t('ui.duplicateUsers'),
        bodyHtml: `<p>${t('ui.mergeTheCountNameAccountsOf', { count: group.count, name: escape(group.username), server: escape(group.users[0].serverName) })}</p>`,
        confirmText: t('ui.merge'),
        onConfirm: async () => {
          // Keep the account still active in Jellyfin, or else the oldest one.
          const target = group.users.find(user => user.isActive) || group.users[0];
          for (const source of group.users) {
            if (source.id !== target.id) await API.postJSON('/api/admin/users/merge', { sourceUserId: source.id, targetUserId: target.id });
          }
          Toast.success(t('ui.accountsMerged'));
          await showDuplicates();
        },
      });
    }));
  };
  onClick('btn-check-duplicates', showDuplicates);
}
