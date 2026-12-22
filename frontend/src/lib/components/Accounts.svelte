<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import type { AccountContext, AccountEntry } from '../account-types';
  let { context }: { context: AccountContext } = $props();
  let accounts = $state<AccountEntry[]>([]);
  let status = $state('');
  let details = $state('');
  let code = $state('');
  let showCode = $state(false);
  let input = $state('');
  let submitting = $state(false);
  let proving = $state(false);
  let syncing = $state(false);
  let unlinking = $state<Record<string, boolean>>({});
  let disposed = false;
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;
  const t = (key: string, params: Record<string, string | number> = {}) => context.I18n.t(key, params);
  const signal = untrack(() => context.State.pageController.signal);
  const alive = () => !disposed && !signal.aborted;
  const multiServer = $derived(context.State.navigation.multiServer);
  const serverAdmin = $derived(context.State.user?.role === 'server_admin');

  async function run(operation: () => Promise<void>) {
    status = '';
    try { await operation(); }
    catch (error) { if (alive()) status = error instanceof Error ? error.message : String(error); }
  }
  async function load() {
    const data = await context.API.getJSON('/api/me/accounts');
    if (alive()) accounts = data.accounts || [];
  }
  async function unlink(id: string) {
    if (unlinking[id]) return;
    unlinking = { ...unlinking, [id]: true };
    await run(async () => {
      const response = await context.API.request('/api/me/accounts/' + encodeURIComponent(id), { method: 'DELETE' });
      if (!response.ok) { const data = await response.json().catch(() => ({})); throw new Error(data.error || t('ui.theAccountCouldNotBeUnlinked')); }
      await load();
      if (alive()) status = t('ui.accountUnlinkedTheNextWrappedUses');
    });
    if (alive()) unlinking = { ...unlinking, [id]: false };
  }
  async function proof() {
    if (proving) return;
    proving = true;
    await run(async () => {
      const data = await context.API.postJSON('/api/me/accounts/proof', {});
      if (!alive()) return;
      showCode = true; code = data.code || '';
      status = t('ui.personalCodeValidFiveMinutesAnd');
      clearTimeout(expiryTimer);
      expiryTimer = setTimeout(() => { if (alive()) { code = ''; status = t('ui.codeExpired'); } }, (data.expiresIn || 0) * 1000);
    });
    if (alive()) proving = false;
  }
  async function link(event: SubmitEvent) {
    event.preventDefault();
    if (submitting) return;
    submitting = true;
    await run(async () => {
      await context.API.postJSON('/api/me/accounts/link', { code: input.trim() });
      if (!alive()) return;
      input = ''; await load();
      if (alive()) status = t('ui.accountLinkedNoExtraRightsGranted');
    });
    if (alive()) submitting = false;
  }
  async function sync() {
    if (syncing) return;
    syncing = true;
    await run(async () => {
      await context.API.postJSON('/api/me/server/sync', {});
      if (alive()) status = t('ui.syncFinished');
    });
    if (alive()) syncing = false;
  }
  onMount(() => {
    void (async () => {
      if (serverAdmin) {
        try {
          const data = await context.API.getJSON('/api/me/server');
          if (alive()) details = (data.servers || []).map(s => t('ui.nameUsersUsersMediaMediaPlays', { name: s.name, users: s.users, media: s.media, plays: s.plays })).join('; ');
        } catch (error) { if (alive()) details = error instanceof Error ? error.message : String(error); }
      }
      if (multiServer && alive()) { submitting = true; await run(load); if (alive()) submitting = false; }
    })();
    return () => { disposed = true; clearTimeout(expiryTimer); };
  });
</script>

<section class="card">
  <h1>{t('ui.myJellyfinAccounts')}</h1>
  {#if multiServer}
    <p>{t('ui.combineYourPersonalStatisticsEachAccount')}</p>
    <details style="margin: 1rem 0;"><summary>{t('ui.howDoILinkAnotherAccount')}</summary><ol style="padding-left: 1.5rem;"><li>{t('ui.signInToTheSecondAccount')}</li><li>{t('ui.comeBackToThisWindowAnd')}</li></ol></details>
    <div style="margin: 1rem 0;">
      {#each accounts as account}
        <p style="display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem; margin-bottom: 0.75rem;"><span>{account.username + ' — ' + account.serverName + (account.current ? ` (${t('ui.currentSession')})` : '')}</span>{#if accounts.length > 1}<button class="btn btn-secondary" disabled={unlinking[account.id]} onclick={() => unlink(account.id)}>{t('ui.unlink')}</button>{/if}</p>
      {/each}
    </div>
    <button class="btn btn-secondary" disabled={proving} onclick={proof}>{t('ui.generateACodeForThisAccount')}</button>
    <output style="overflow-wrap: anywhere; display: block; margin: 1rem 0;" hidden={!showCode}>{code}</output>
    <form style="display: grid; gap: 0.75rem; margin: 1rem 0;" onsubmit={link}><label>{t('ui.codeOfTheAccountToLink')} <input class="form-input" required autocomplete="off" maxlength="43" bind:value={input}></label><button class="btn btn-primary" disabled={submitting}>{t('ui.linkMyAccount')}</button></form>
    <a class="btn btn-secondary" href="/wrapped/me?combined=1" data-link>{t('ui.myPrivateMultiServerWrapped')}</a>
  {:else}
    <p>{t('ui.accountLinkingIsAvailableOnlyWith')}</p>
  {/if}
  <p role="status">{status}</p>
  {#if serverAdmin}
    <section><h2>{t('ui.myServerAdministration')}</h2><p>{details}</p><button class="btn btn-secondary" disabled={syncing} onclick={sync}>{t('ui.syncMyServer')}</button></section>
  {/if}
</section>
