<script lang="ts">
  // Content of the saved filters dialog.
  import { addSavedFilter, readSavedFilters, storeSavedFilters, type SavedFilter } from '../playback/saved-filters';

  let { t, currentURL, onerror }: { t: (key: string) => string; currentURL: () => string; onerror: (message: string) => void } = $props();

  let saved = $state.raw(readSavedFilters());

  function store(next: SavedFilter[]) {
    saved = next;
    try { storeSavedFilters(next); } catch (error) { onerror((error as Error).message); }
  }

  function add(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    const form = event.currentTarget;
    const name = String(new FormData(form).get('name')).trim();
    if (!name) return;
    store(addSavedFilter(saved, name, currentURL()));
    form.reset();
  }

  function open(entry: SavedFilter) {
    const url = new URL(entry.url || '/logs', location.origin);
    if (url.origin === location.origin && url.pathname === '/logs') location.assign(url.pathname + url.search);
  }
</script>

<div class="history-saved-list">
  {#key saved}
    {#each saved as entry, index}
      <div>
        <button type="button" class="btn btn-secondary" data-load-filter={index} onclick={() => open(entry)}>{entry.name}</button>
        <button type="button" class="btn btn-secondary" data-remove-filter={index} aria-label={t('common.delete')} onclick={() => store(saved.filter(other => other !== entry))}>×</button>
      </div>
    {:else}
      <p>{t('common.noData')}</p>
    {/each}
  {/key}
</div>
<form class="history-save-form" onsubmit={add}>
  <label><input name="name" class="form-input" maxlength="80" required aria-label={t('common.filterName')} placeholder={t('common.filterName')}></label>
  <button class="btn btn-primary">{t('common.saveCurrentFilter')}</button>
</form>
