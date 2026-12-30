<script lang="ts">
  // Filter form. Fields start from the applied filters; what is typed counts only once submitted.
  import { untrack } from 'svelte';
  import { isPhone, showOnPhone } from '../../runtime/phone';
  import { playMethod } from '../playback/method';
  import type { HistoryView, ProfileHistoryModel } from './profile-history.svelte';

  let { model, view }: { model: ProfileHistoryModel; view: HistoryView } = $props();

  const SORTS = [['date_desc', 'sortDateDesc'], ['date_asc', 'sortDateAsc'], ['duration_desc', 'sortDurationDesc'], ['duration_asc', 'sortDurationAsc']] as const;
  const TYPES = [['', 'common.all'], ['Movie', 'logs.moviesFilter'], ['Episode', 'logs.seriesFilter'], ['Audio', 'logs.musicFilter'], ['AudioBook', 'logs.booksFilter']] as const;
  const FIELDS = ['query', 'sort', 'client', 'audio', 'subtitle', 'dateFrom', 'dateTo'];

  const t = (key: string) => model.t(key);
  const conversion = playMethod(t, 'Transcode');
  const direct = playMethod(t, 'DirectPlay');
  const PRESETS = [
    { preset: 'all', label: t('common.all') },
    { preset: 'transcode', label: `⚡ ${conversion.label}`, hint: conversion.hint },
    { preset: 'directPlay', label: `🚀 ${direct.label}`, hint: direct.hint },
    { preset: '4k', label: '🌟 4K' },
    { preset: 'zapped', label: t('logs.quickZapped') },
  ];
  const { params } = $derived(view);
  const value = (key: string) => params.get(key) || '';
  const types = $derived(value('type').split(',').filter(Boolean));
  const filtered = $derived([...params.keys()].some(key => !['cols', 'page'].includes(key)));

  let form: HTMLFormElement;
  let advancedOpen = $state(untrack(() => model.advancedOpen));

  function toggleAdvanced() {
    model.advancedOpen = !model.advancedOpen;
    advancedOpen = model.advancedOpen;
  }

  const endDate = () => form.elements.namedItem('dateTo') as HTMLInputElement;
  const clearDateError = () => endDate().setCustomValidity('');

  /** On a phone the filters hide the list: once chosen, they give way to the results. */
  async function applyAndShow(updates: Record<string, string>) {
    if (isPhone()) model.advancedOpen = false;
    if (await model.applyFilters(updates)) showOnPhone('.profile-history-table');
  }

  function submit(show = false) {
    const values = new FormData(form);
    const from = values.get('dateFrom');
    const to = values.get('dateTo');
    if (from && to && from > to) {
      endDate().setCustomValidity(t('logs.invalidDates'));
      form.reportValidity();
      return;
    }
    clearDateError();
    const updates = Object.fromEntries(FIELDS.map(key => [key, String(values.get(key) || '').trim()]));
    const filters = { ...updates, hideZapped: values.has('hideZapped') ? 'true' : 'false' };
    if (show) void applyAndShow(filters);
    else void model.applyFilters(filters);
  }

  function choosePreset(preset: string) {
    void applyAndShow({
      playMethod: preset === 'transcode' ? 'Transcode' : preset === 'directPlay' ? 'DirectPlay' : '',
      resolution: preset === '4k' ? '4K' : '',
      hideZapped: preset === 'zapped' ? 'false' : 'true',
    });
  }

  /** Types already chosen come from the address, also while an answer is awaited. */
  function toggleType(type: string) {
    const chosen = (model.params.get('type') || '').split(',').filter(Boolean);
    const next = !type ? [] : chosen.includes(type) ? chosen.filter(other => other !== type) : [...chosen, type];
    void applyAndShow({ type: next.join(',') });
  }
</script>

{#snippet field(name: string, label: string, placeholder = '', type: 'text' | 'date' = 'text')}
  <label>{t(label)}<input class="form-input" {type} {name} value={value(name)} {placeholder} disabled={model.loading} oninput={type === 'date' ? clearDateError : undefined}></label>
{/snippet}

<form id="profile-history-form" bind:this={form} onsubmit={event => { event.preventDefault(); submit(true); }}>
  <div class="profile-history-toolbar">
    <div class="profile-history-search">
      <input class="form-input" type="search" name="query" aria-label={t('common.search')} value={value('query')} placeholder={t('userProfile.searchTitle')} disabled={model.loading}>
    </div>
    <div class="profile-history-tools">
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        id="profile-saved-filters"
        aria-expanded={model.menuStates.saved}
        disabled={model.loading}
        onclick={() => model.openMenu('saved')}
      >{t('common.savedFilters')}</button>
      <button
        type="button"
        class="btn btn-secondary btn-sm"
        id="profile-columns"
        aria-expanded={model.menuStates.columns}
        disabled={model.loading}
        onclick={() => model.openMenu('columns')}
      >{t('logs.columns')}</button>
      <div class="profile-exports">
        <button type="button" data-export="csv" disabled={model.exportLocked.csv} onclick={() => model.export('csv')}>↓ CSV</button>
        <button type="button" data-export="json" disabled={model.exportLocked.json} onclick={() => model.export('json')}>↓ JSON</button>
      </div>
    </div>
  </div>
  <div class="profile-filter-divider">
    <div class="profile-filter-controls">
      <label class="profile-checkbox"><input name="hideZapped" type="checkbox" checked={params.get('hideZapped') !== 'false'} disabled={model.loading} onchange={() => submit()}>{t('logs.hideZapped')}</label>
      <button type="button" class="btn btn-secondary btn-sm" id="profile-filter-toggle" aria-expanded={advancedOpen} disabled={model.loading} onclick={toggleAdvanced}>☷ {t('common.filters')}</button>
      {#if filtered}
        <button type="button" class="btn btn-ghost btn-sm profile-reset" id="profile-filter-reset" disabled={model.loading} onclick={() => model.clearFilters()}>↶ {t('common.reset')}</button>
      {/if}
      <select name="sort" class="form-select" aria-label={t('logs.sortBy')} disabled={model.loading} onchange={() => submit()}>
        {#each SORTS as [sort, label] (sort)}
          <option value={sort} selected={(value('sort') || 'date_desc') === sort}>{t('logs.' + label)}</option>
        {/each}
      </select>
      <button class="btn btn-primary btn-sm" type="submit" disabled={model.loading}>{t('common.search')}</button>
    </div>
    <div class="profile-advanced" hidden={!advancedOpen}>
      <div>
        <h4>{t('logs.quickPresets')}</h4>
        <div class="profile-filter-chips">
          {#each PRESETS as { preset, label, hint } (preset)}
            <button type="button" data-preset={preset} title={hint} disabled={model.loading} onclick={() => choosePreset(preset)}>{label}</button>
          {/each}
        </div>
      </div>
      <div>
        <h4>{t('logs.typeFilter')}</h4>
        <div class="profile-filter-chips">
          {#each TYPES as [type, label] (type)}
            <button type="button" data-type={type} class={{ active: type ? types.includes(type) : !types.length }} disabled={model.loading} onclick={() => toggleType(type)}>{t(label)}</button>
          {/each}
        </div>
      </div>
      <div class="profile-advanced-fields">
        {@render field('client', 'logs.clientFilter', 'Jellyfin Web, Android')}
        {@render field('audio', 'logs.audioFilter', 'aac, fre, eng')}
        {@render field('subtitle', 'logs.subtitleFilter', 'subrip, eng, fre')}
        <div class="profile-date-fields">
          {@render field('dateFrom', 'logs.dateFrom', '', 'date')}
          {@render field('dateTo', 'logs.dateTo', '', 'date')}
        </div>
      </div>
    </div>
  </div>
</form>
