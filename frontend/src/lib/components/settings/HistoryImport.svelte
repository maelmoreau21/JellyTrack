<script lang="ts">
  import { onMount } from 'svelte';
  import type { BackupContext, HistoryImportReport } from '../../backup-types';

  let { context, locked = false }: { context: BackupContext; locked?: boolean } = $props();
  let servers = $state<{ id: string; name: string }[]>([]);
  let serverId = $state('');
  let files = $state<FileList>();
  let keepMissing = $state(false);
  let report = $state<HistoryImportReport | null>(null);
  let working = $state<'analyzing' | 'importing' | null>(null);
  let feedback = $state<{ text: string; error?: boolean } | null>(null);
  let disposed = false;
  const alive = () => !disposed && !context.signal?.aborted;
  const t = (key: string, values?: Record<string, unknown>) => context.i18n.t('settings.historyImport.' + key, values);
  const number = (value: number) => value.toLocaleString(context.i18n.locale);
  const day = (value: string) => new Date(value).toLocaleDateString(context.i18n.locale);
  // The rows left out are only worth showing when there are some.
  const counts = $derived(report ? [
    ['found', report.total], ['toImport', report.imported],
    ...([['duplicates', report.duplicates], ['unknownUsers', report.unknownUsers], ['missingTitles', report.missingTitles], ['excluded', report.excluded], ['invalid', report.invalid]] as [string, number][]).filter(([, count]) => count > 0),
  ] as [string, number][] : []);

  // A count is only true for the choices it was made with.
  function changed() { report = null; feedback = null; }

  async function send(dryRun: boolean) {
    const file = files?.[0];
    if (!file || working) return;
    working = dryRun ? 'analyzing' : 'importing';
    feedback = null;
    try {
      if (file.size > 100 * 1024 * 1024) throw new Error(t('tooLarge'));
      const query = new URLSearchParams({ serverId, keepMissing: String(keepMissing), dryRun: String(dryRun) });
      const response = await context.api.request('/api/backup/import-history?' + query, {
        method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file
      });
      const data = await response.json().catch(() => ({}));
      if (!response.ok) throw new Error(response.status === 422 ? t('invalidFile') : response.status === 413 ? t('tooLarge') : data.error || context.i18n.t('common.networkError'));
      if (!alive()) return;
      if (dryRun) {
        report = data.report;
        if (!data.report.imported) feedback = { text: t('nothing') };
      } else {
        report = null;
        feedback = { text: t('done', { count: number(data.report.imported) }) };
      }
    } catch (error) {
      if (alive()) { report = null; feedback = { text: error instanceof Error ? error.message : context.i18n.t('common.networkError'), error: true }; }
    } finally { if (alive()) working = null; }
  }

  onMount(() => {
    void context.api.getJSON('/api/settings/jellyfin-servers').then(data => {
      if (!alive()) return;
      servers = data.servers || [];
      serverId = servers[0]?.id || '';
    }).catch(error => { if (alive()) feedback = { text: error.message, error: true }; });
    return () => { disposed = true; };
  });
</script>

<section class="settings-nested settings-history-import" aria-busy={working ? 'true' : undefined}>
  <h3>{t('title')}</h3>
  <p class="settings-help">{t('desc')}</p>
  <p class="settings-help">{t('where')}</p>
  <form data-form="import-history" onsubmit={event => { event.preventDefault(); void send(true); }}>
    {#if servers.length > 1}
      <label class="settings-field"><span>{t('server')}</span>
        <select class="form-input" name="historyServer" disabled={!!working} bind:value={serverId} onchange={changed}>
          {#each servers as server (server.id)}<option value={server.id}>{server.name}</option>{/each}
        </select>
      </label>
    {/if}
    <label class="settings-field"><span>{t('file')}</span>
      <input type="file" class="form-input" name="historyFile" accept=".db,.tsv,.json,.jsonl" required disabled={!!working} bind:files onchange={changed}>
    </label>
    <label class="settings-switch-row"><span><strong>{t('keepMissing')}</strong><small class="settings-help">{t('keepMissingHint')}</small></span>
      <input type="checkbox" class="settings-switch" name="historyKeepMissing" disabled={!!working} bind:checked={keepMissing} onchange={changed}>
    </label>
    <div class="settings-footer">
      <button type="submit" class="btn {report?.imported ? 'btn-secondary' : 'btn-primary'}" disabled={locked || !!working || !serverId}>{t(working === 'analyzing' ? 'analyzing' : 'analyze')}</button>
    </div>
  </form>
  {#if feedback}
    <div class="settings-message {feedback.error ? 'error' : 'success'}" role={feedback.error ? 'alert' : 'status'}>{feedback.text}</div>
  {/if}
  {#if report}
    <div class="settings-summary" data-history-report role="status">
      {#each counts as [name, count] (name)}<div data-count={name}><small>{t(name)}</small><strong>{number(count)}</strong></div>{/each}
      {#if report.first && report.last}<div><small>{t('period')}</small><strong>{day(report.first)} – {day(report.last)}</strong></div>{/if}
    </div>
    {#if report.imported}
      <div class="settings-footer"><button type="button" class="btn btn-primary" data-action="import-history" disabled={locked || !!working} onclick={() => send(false)}>{t(working === 'importing' ? 'importing' : 'confirm')}</button></div>
    {/if}
  {/if}
</section>
