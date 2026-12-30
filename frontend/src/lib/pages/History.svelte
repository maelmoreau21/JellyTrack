<script lang="ts">
  // Playback history of every user, for administrators.
  import { onMount, untrack } from 'svelte';
  import { icon, type App } from '../runtime/app';
  import HistoryAlerts from '../components/history/HistoryAlerts.svelte';
  import HistoryDialog from '../components/history/HistoryDialog.svelte';
  import HistoryFilters from '../components/history/HistoryFilters.svelte';
  import HistoryPagination from '../components/history/HistoryPagination.svelte';
  import HistoryTable from '../components/history/HistoryTable.svelte';
  import SavedFilters from '../components/history/SavedFilters.svelte';
  import SessionDetails from '../components/history/SessionDetails.svelte';
  import { DEFAULT_COLUMNS, HistoryModel } from '../components/history/history-model.svelte';
  import ColumnOptions from '../components/playback/ColumnOptions.svelte';
  import type { PlaybackItem } from '../components/playback/types';

  let { app }: { app: App } = $props();
  const model = untrack(() => new HistoryModel(app));
  const t = model.t;

  let filters: HistoryFilters;
  let dialog = $state<HistoryDialog>();
  let opened = $state.raw<{ kind: 'columns' } | { kind: 'saved' } | { kind: 'session'; item: PlaybackItem } | null>(null);
  const closed = () => { opened = null; };

  onMount(() => model.start());

  function resetColumns() {
    model.setColumns([...DEFAULT_COLUMNS]);
    dialog?.close();
  }
</script>

<section id="playback-history-page" class="history-recovery">
  <header class="history-header">
    <div>
      <h1 class="page-title">{@html icon('clock')} {t('logs.title')}</h1>
      <p class="page-subtitle">{t('logs.description')}<span id="history-summary">{model.summary}</span></p>
    </div>
  </header>
  <div id="history-playback-panel">
    <HistoryAlerts {app} alerts={model.alerts} {t} onaddress={address => filters.search(address)} />
    <HistoryFilters bind:this={filters} {model} onsaved={() => { opened = { kind: 'saved' }; }} oncolumns={() => { opened = { kind: 'columns' }; }} />
    <div id="history-status" role="status" aria-live="polite">
      {#if model.status.failed}
        <span role="alert">{model.status.message}</span>
        <button type="button" id="history-retry" class="btn btn-secondary btn-sm" onclick={() => model.load()}>{t('common.retry')}</button>
      {:else}{model.status.message}{/if}
    </div>
    <div id="history-table" class="history-table" aria-busy={model.loading}>
      {#key model.view}
        {#if model.view}
          <HistoryTable {app} {model} view={model.view} onopen={item => { opened = { kind: 'session', item }; }} />
        {/if}
      {/key}
    </div>
    <nav id="history-pagination" class="history-pagination" aria-label="Pagination">
      {#if model.pagination}
        <HistoryPagination pagination={model.pagination} {t} onpage={page => model.goToPage(page)} />
      {/if}
    </nav>
  </div>
  {#if opened?.kind === 'session'}
    <HistoryDialog bind:this={dialog} title={opened.item.title || ''} closeLabel={t('common.close')} onclose={closed}>
      <SessionDetails {app} item={opened.item} labels={model.labels} />
    </HistoryDialog>
  {:else if opened?.kind === 'columns'}
    <HistoryDialog bind:this={dialog} title={t('logs.columns')} closeLabel={t('common.close')} size="history-small-dialog" onclose={closed}>
      <ColumnOptions class="history-column-options" columns={model.columns} labels={model.labels} onchange={columns => model.setColumns(columns)} />
      <button type="button" class="btn btn-secondary" data-default onclick={resetColumns}>{t('common.reset')}</button>
    </HistoryDialog>
  {:else if opened?.kind === 'saved'}
    <HistoryDialog bind:this={dialog} title={t('common.savedFilters')} closeLabel={t('common.close')} size="history-small-dialog" onclose={closed}>
      <SavedFilters {t} currentURL={() => '/logs?' + model.params} onerror={message => { model.status = { message }; }} />
    </HistoryDialog>
  {/if}
</section>
