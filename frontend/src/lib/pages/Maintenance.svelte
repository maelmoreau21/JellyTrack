<script lang="ts">
  // Occasional database maintenance started by an administrator.
  import { untrack, type Snippet } from 'svelte';
  import type { App } from '../runtime/app';

  interface DuplicateUser { id: string; serverName: string; isActive: boolean }
  interface DuplicateGroup { username: string; count: number; users: DuplicateUser[] }

  let { app }: { app: App } = $props();
  const { I18n, API, Toast, Modal } = untrack(() => app);
  const t = (key: string, params?: Record<string, string | number>) => String(I18n.t(key, params));

  let busy = $state({ orphans: false, consolidate: false, duplicates: false });
  let duplicates = $state<DuplicateGroup[] | null>(null);
  let merging = $state<DuplicateGroup | null>(null);

  // One request at a time: the button stays disabled until the server answers.
  async function run(task: keyof typeof busy, operation: () => Promise<void>) {
    busy[task] = true;
    try { await operation(); } catch (error) { Toast.error((error as Error).message); }
    busy[task] = false;
  }

  const closeOrphans = () => run('orphans', async () => {
    await API.postJSON('/api/admin/integrity-cleanup', {});
    Toast.success(t('ui.done'));
  });
  const consolidate = () => run('consolidate', async () => {
    await API.postJSON('/api/admin/consolidate-history', { mergeWindowMinutes: 30 });
    Toast.success(t('ui.done'));
  });
  async function showDuplicates() {
    const response = await API.getJSON('/api/admin/users/duplicates') as { duplicates?: DuplicateGroup[] };
    duplicates = response.duplicates || [];
  }

  function confirmMerge(group: DuplicateGroup) {
    merging = group;
    Modal.showAction({
      title: t('ui.duplicateUsers'),
      body: mergeBody,
      confirmText: t('ui.merge'),
      onConfirm: async () => {
        // Keep the account still active in Jellyfin, or else the oldest one.
        const target = group.users.find(user => user.isActive) || group.users[0]!;
        for (const source of group.users) {
          if (source.id !== target.id) await API.postJSON('/api/admin/users/merge', { sourceUserId: source.id, targetUserId: target.id });
        }
        Toast.success(t('ui.accountsMerged'));
        await showDuplicates();
      },
    });
  }
</script>

{#snippet card(icon: string, title: string, text: string, content: Snippet)}
  <div class="card u-mb-1">
    <div class="card-header"><div class="card-title">{icon} {title}</div></div>
    <p class="text-muted-foreground text-sm u-mb-1">{text}</p>
    {@render content()}
  </div>
{/snippet}

{#snippet orphansAction()}
  <button type="button" class="btn btn-secondary btn-sm" id="btn-fix-orphans" disabled={busy.orphans} onclick={closeOrphans}>{t('ui.closeOrphanedSessions')}</button>
{/snippet}

{#snippet duplicatesAction()}
  <div id="duplicates-list">
    {#if !duplicates}
      <button type="button" class="btn btn-secondary btn-sm" id="btn-check-duplicates" disabled={busy.duplicates} onclick={() => run('duplicates', showDuplicates)}>{t('ui.findDuplicates')}</button>
    {:else}
      {#each duplicates as group, index (group)}
        <p class="u-flex u-items-center u-justify-space-between u-gap-1 u-mb-0_5">
          <span><b>{group.username}</b> · {group.users[0]?.serverName} · {t('ui.countAccounts', { count: group.count })}</span>
          <button type="button" class="btn btn-secondary btn-sm" data-merge={index} onclick={() => confirmMerge(group)}>{t('ui.merge')}</button>
        </p>
      {:else}
        {t('ui.noDuplicateUser')}
      {/each}
    {/if}
  </div>
{/snippet}

{#snippet consolidateAction()}
  <button type="button" class="btn btn-secondary btn-sm" id="btn-consolidate" disabled={busy.consolidate} onclick={consolidate}>{t('ui.joinPlays')}</button>
{/snippet}

{#snippet mergeBody()}
  <p>{merging && t('ui.mergeTheCountNameAccountsOf', { count: merging.count, name: merging.username, server: merging.users[0]?.serverName ?? '' })}</p>
{/snippet}

<div class="page-header"><div>
  <h1 class="page-title">{t('ui.databaseMaintenance')}</h1>
  <p class="page-subtitle">{t('ui.occasionalToolsSafeForCompletedPlays')}</p>
</div></div>
{@render card('🧹', t('ui.orphanedSessions'), t('ui.closesPlaysLeftOpenAfterA'), orphansAction)}
{@render card('👥', t('ui.duplicateUsers'), t('ui.findsAccountsWithTheSameName'), duplicatesAction)}
{@render card('⏱️', t('ui.fragmentedPlays'), t('ui.joinsThePartsOfOneViewing'), consolidateAction)}
