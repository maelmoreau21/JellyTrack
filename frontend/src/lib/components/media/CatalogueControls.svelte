<script lang="ts">
  // Categories, search, sorting and filters. Each change reloads the page with a new address.
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { extraTypes, readCategories, readSort, removableFilters, sorts } from './catalogue';
  import type { MediaServices } from './services';

  let { s, recent }: { s: MediaServices; recent: boolean } = $props();

  const params = untrack(() => s.query());
  const { categories, extras, isActive, toggle } = untrack(() => readCategories(params, recent));
  const sort = readSort(params);
  const type = params.get('type') || '';
  const extraType = extraTypes.includes(type) ? type : params.get('types') === 'all' ? 'all' : '';
  let search = $state(params.get('q') || '');
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Leaving the page cancels the search; a list that failed to load does not.
  const { signal } = untrack(() => s.app.State.pageController);

  const show = (updates: Record<string, string>) => s.update({ ...updates, page: '' });

  function searchSoon() {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (signal.aborted) return;
      const text = search.trim();
      void show({ q: text.length >= 2 ? text : '' });
    }, 400);
  }

  function clearSearch() {
    clearTimeout(timer);
    void show({ q: '' });
  }

  function showExtras(value: string) {
    void show({ types: value === 'all' ? 'all' : '', type: value === 'all' ? '' : value, excludeTypes: '' });
  }
</script>

<div class="mr-control-row">
  <div class={['segmented-control mr-categories', { 'mr-recent-categories': recent }]}>
    {#each categories as { id, label, icon } (id)}
      <button
        type="button"
        data-category={id}
        class={['segment-btn', { active: isActive(id) }]}
        aria-pressed={isActive(id)}
        title={s.t(label)}
        onclick={() => show({ excludeTypes: toggle(id), type: '', types: '' })}
      ><Icon name={icon} /><span>{s.t(label)}</span></button>
    {/each}
  </div>
  {#if !recent}
    <div class="mr-search">
      <Icon name="search" />
      <input type="search" id="mr-search" placeholder={s.t('search')} aria-label={s.t('search')} bind:value={search} oninput={searchSoon}>
      <button type="button" id="mr-search-clear" aria-label={s.t('clear')} hidden={!search} onclick={clearSearch}>✕</button>
    </div>
  {/if}
</div>
<div class="mr-secondary-controls">
  {#if !recent}
    <label for="mr-sort">
      {s.t('media.sortBy')}
      <select id="mr-sort" class="form-select" onchange={event => show({ sortBy: event.currentTarget.value, sort: '' })}>
        {#each sorts as [value, label] (value)}
          <option {value} selected={value === sort}>{s.t(label)}</option>
        {/each}
      </select>
    </label>
    <details class="mr-extra-filters" open={extras}>
      <summary>{s.t('extras')}</summary>
      <select class="form-select" id="mr-extra-types" aria-label={s.t('extras')} onchange={event => showExtras(event.currentTarget.value)}>
        <option value="" selected={!extraType}>{s.t('parents')}</option>
        <option value="all" selected={extraType === 'all'}>{s.t('allTypes')}</option>
        {#each extraTypes as value (value)}
          <option {value} selected={value === extraType}>{s.type(value)}</option>
        {/each}
      </select>
    </details>
  {/if}
  {#each removableFilters.filter(name => params.get(name)) as name (name)}
    <button class="badge mr-filter-chip" type="button" data-remove-filter={name} onclick={() => show({ [name]: '' })}>{params.get(name)} ✕</button>
  {/each}
</div>
