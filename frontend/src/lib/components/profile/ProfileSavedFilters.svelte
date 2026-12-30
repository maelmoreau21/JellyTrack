<script lang="ts">
  // Content of the saved filters menu.
  import { flushSync } from 'svelte';
  import { addSavedFilter, MAXIMUM_SAVED, readSavedFilters, storeSavedFilters, type SavedFilter } from '../playback/saved-filters';

  let { t, params, onopen }: { t: (key: string) => string; params: URLSearchParams; onopen: (path: string | null) => void } = $props();

  let saved = $state.raw(readSavedFilters());
  let naming = $state(false);
  let nameField: HTMLInputElement;

  function store(next: SavedFilter[]) {
    storeSavedFilters(next);
    saved = next;
  }

  function startNaming() {
    flushSync(() => { naming = true; });
    nameField.focus();
  }

  function add(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    const name = nameField.value.trim();
    if (!name) return;
    store(addSavedFilter(saved, name, location.pathname + '?' + params));
    event.currentTarget.reset();
    naming = false;
  }

  function open(entry: SavedFilter) {
    const url = new URL(entry.url || location.pathname + '?' + (entry.query || ''), location.origin);
    onopen(url.origin === location.origin ? url.pathname + url.search : null);
  }
</script>

<div class="profile-saved-list">
  {#key saved}
    {#each saved as entry, index}
      <div>
        <button type="button" data-load-filter={index} class="btn btn-secondary" onclick={() => open(entry)}>{entry.name}</button>
        <button type="button" data-remove-filter={index} aria-label={t('common.delete')} onclick={() => store(saved.filter(other => other !== entry))}>×</button>
      </div>
    {:else}
      <p>{t('common.noData')}</p>
    {/each}
  {/key}
</div>
<button type="button" class="btn btn-ghost profile-save-start" hidden={naming} disabled={saved.length >= MAXIMUM_SAVED} onclick={startNaming}>{t('common.saveCurrentFilter')}</button>
<form class="profile-save-form" hidden={!naming} onsubmit={add}>
  <label><input bind:this={nameField} class="form-input" name="name" aria-label={t('common.filterName')} placeholder={t('common.filterName')} maxlength="80" required></label>
  <button type="submit" class="btn btn-primary">{t('common.save')}</button>
</form>
