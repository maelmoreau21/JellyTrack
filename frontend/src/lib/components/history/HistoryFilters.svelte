<script lang="ts">
  import { flushSync, tick } from 'svelte';
  import { icon } from '../../runtime/app';
  import { isPhone, showOnPhone } from '../../runtime/phone';
  import { playMethod } from '../playback/method';
  import type { ChipGroup, HistoryModel } from './history-model.svelte';

  let { model, onsaved, oncolumns }: { model: HistoryModel; onsaved: () => void; oncolumns: () => void } = $props();

  const SORTS = [['date_desc', 'sortDateDesc'], ['date_asc', 'sortDateAsc'], ['duration_desc', 'sortDurationDesc'], ['duration_asc', 'sortDurationAsc']] as const;
  const PRESETS = [['all', 'quickAll'], ['transcode', 'Transcode'], ['directPlay', 'DirectPlay'], ['4k', 'quick4K'], ['zapped', 'quickZapped']] as const;
  const TYPES = [['', 'common.all'], ['Movie', 'logs.moviesFilter'], ['Episode', 'logs.seriesFilter'], ['Audio', 'logs.musicFilter'], ['AudioBook', 'logs.booksFilter']] as const;
  const DETAIL_FIELDS = [
    { name: 'client', label: 'clientFilter', type: 'text', placeholder: 'Jellyfin Web, Android' },
    { name: 'audio', label: 'audioFilter', type: 'text', placeholder: 'aac, fre, eng' },
    { name: 'subtitle', label: 'subtitleFilter', type: 'text', placeholder: 'subrip, eng, fre' },
    { name: 'dateFrom', label: 'dateFrom', type: 'date', placeholder: '' },
    { name: 'dateTo', label: 'dateTo', type: 'date', placeholder: '' },
  ] as const;
  const METHODS = ['DirectPlay', 'DirectStream', 'Transcode', 'Download'];
  const isMethod = (label: string) => METHODS.includes(label);
  const presetHint = (value: string) => value === 'transcode' ? playMethod(t, 'Transcode').hint : value === 'directPlay' ? playMethod(t, 'DirectPlay').hint : '';
  const HOURS = Array.from({ length: 24 }, (_, hour) => String(hour));

  const t = (key: string) => model.t(key);
  const param = (key: string) => model.params.get(key) || '';
  const zappedHidden = () => model.params.get('hideZapped') !== 'false';

  let form: HTMLFormElement;
  let advancedToggle: HTMLButtonElement;
  let advancedOpen = $state(false);
  let fields = $state({
    query: param('query'),
    hideZapped: zappedHidden(),
    sort: param('sort') || 'date_desc',
    client: param('client'),
    audio: param('audio'),
    subtitle: param('subtitle'),
    dateFrom: param('dateFrom'),
    dateTo: param('dateTo'),
    playMethod: param('playMethod'),
    resolution: param('resolution'),
    hour: param('hour'),
  });

  const applied = $derived(model.applied);
  const typeActive = (value: string) => value ? (applied.get('type') || '').split(',').includes(value) : !applied.get('type');
  const serverActive = (id: string) => !id ? !applied.get('servers') : (applied.get('servers') || '').split(',').includes(id);
  function presetActive(value: string) {
    if (value === 'transcode') return applied.get('playMethod') === 'Transcode';
    if (value === 'directPlay') return applied.get('playMethod') === 'DirectPlay';
    if (value === '4k') return applied.get('resolution') === '4K';
    if (value === 'zapped') return applied.get('hideZapped') === 'false';
    return !applied.get('playMethod') && !applied.get('resolution') && applied.get('hideZapped') !== 'false';
  }

  const endDate = () => form.elements.namedItem('dateTo') as HTMLInputElement;
  const clearDateError = () => endDate().setCustomValidity('');

  /** On a phone the filters hide the list: once chosen, they give way to the results. */
  async function submitAndShow() {
    if (!submit() || !isPhone()) return;
    const inPanel = document.activeElement?.closest('#history-advanced');
    advancedOpen = false;
    await tick();
    if (inPanel) advancedToggle.focus({ preventScroll: true });
    else if (document.activeElement instanceof HTMLInputElement) document.activeElement.blur();
    await model.loaded;
    showOnPhone(model.status.failed ? '#history-status' : '#history-table');
  }

  /** Whether the filters were valid and applied. */
  function submit(): boolean {
    flushSync();
    const values = new FormData(form);
    const from = values.get('dateFrom');
    const to = values.get('dateTo');
    if (from && to && from > to) {
      endDate().setCustomValidity(t('logs.invalidDates'));
      form.reportValidity();
      return false;
    }
    clearDateError();
    model.applyForm(values);
    return true;
  }

  function reset() {
    Object.assign(fields, {
      query: '', hideZapped: true, sort: 'date_desc', client: '', audio: '', subtitle: '', dateFrom: '', dateTo: '', playMethod: '', resolution: '', hour: '',
    });
    // A date typed in part has an empty value: only writing to the field clears it.
    for (const name of ['dateFrom', 'dateTo']) (form.elements.namedItem(name) as HTMLInputElement).value = '';
    clearDateError();
    model.clearFilters();
  }

  function choosePreset(preset: string) {
    model.applyPreset(preset);
    fields.playMethod = param('playMethod');
    fields.resolution = param('resolution');
    fields.hideZapped = zappedHidden();
    void submitAndShow();
  }

  function toggleChip(group: ChipGroup, value: string) {
    model.toggleValue(group, value);
    if (group === 'type') void submitAndShow();
    else submit();
  }

  export function search(query: string) {
    fields.query = query;
    submit();
  }
</script>

{#snippet serverChip(id: string, name: string)}
  <button class={['btn btn-secondary btn-sm', { active: serverActive(id) }]} type="button" aria-pressed={serverActive(id)} data-server={id} onclick={() => toggleChip('servers', id)}>{name}</button>
{/snippet}

<form id="history-filters" class="card history-filter-card" bind:this={form} onsubmit={event => { event.preventDefault(); void submitAndShow(); }}>
  <div class="history-search-toolbar">
    <input name="query" type="search" class="form-input" aria-label={t('common.search')} placeholder={t('logs.searchPlaceholder')} bind:value={fields.query}>
    <button type="button" class="btn btn-secondary" id="history-saved" onclick={onsaved}>{@html icon('bookmark')} {t('common.savedFilters')}</button>
    <button type="button" class="btn btn-secondary" id="history-columns" onclick={oncolumns}>{@html icon('columns')} {t('logs.columns')}</button>
  </div>
  <div id="history-server-filter" hidden={model.servers.length < 2}>
    {#if model.servers.length > 1}
      <div class="history-chips">
        {@render serverChip('', t('common.allServers'))}
        {#each model.servers as server}
          {@render serverChip(server.id, server.name)}
        {/each}
      </div>
    {/if}
  </div>
  <div class="history-filter-toolbar">
    <label class="history-checkbox"><input name="hideZapped" type="checkbox" bind:checked={fields.hideZapped} onchange={submit}>{t('logs.hideZapped')}</label>
    <button
      type="button"
      class="btn btn-secondary"
      id="history-advanced-toggle"
      bind:this={advancedToggle}
      aria-expanded={advancedOpen}
      aria-controls="history-advanced"
      onclick={() => { advancedOpen = !advancedOpen; }}
    >{@html icon('filter')} {t('common.filters')}</button>
    <button type="button" class="btn btn-secondary" id="history-reset" hidden={!model.filtered} onclick={reset}>{@html icon('refresh')} {t('common.reset')}</button>
    <select name="sort" class="form-select" aria-label={t('logs.sortBy')} bind:value={fields.sort} onchange={submit}>
      {#each SORTS as [value, label] (value)}
        <option {value}>{t('logs.' + label)}</option>
      {/each}
    </select>
    <button class="btn btn-primary" type="submit">{t('common.search')}</button>
    <div class="history-exports">
      <button type="button" data-export="csv" disabled={model.exportLocked.csv} onclick={() => model.export('csv')}>{@html icon('download')} CSV</button>
      <button type="button" data-export="json" disabled={model.exportLocked.json} onclick={() => model.export('json')}>{@html icon('download')} JSON</button>
    </div>
  </div>
  <div id="history-advanced" class="history-advanced" hidden={!advancedOpen}>
    <div>
      <!-- svelte-ignore a11y_label_has_associated_control -->
      <label>{t('logs.quickPresets')}</label>
      <div class="history-chips">
        {#each PRESETS as [value, label] (value)}
          <button type="button" class={['btn btn-secondary btn-sm', { active: presetActive(value) }]} data-preset={value} title={presetHint(value) || undefined} onclick={() => choosePreset(value)}>{isMethod(label) ? playMethod(t, label).label : t('logs.' + label)}</button>
        {/each}
      </div>
    </div>
    <div>
      <!-- svelte-ignore a11y_label_has_associated_control -->
      <label>{t('logs.typeFilter')}</label>
      <div class="history-chips">
        {#each TYPES as [value, label] (value)}
          <button type="button" class={['btn btn-secondary btn-sm', { active: typeActive(value) }]} data-type={value} onclick={() => toggleChip('type', value)}>{t(label)}</button>
        {/each}
      </div>
    </div>
    <div class="history-advanced-fields">
      {#each DETAIL_FIELDS as { name, label, type, placeholder } (name)}
        <label>{t('logs.' + label)}<input {name} {type} class="form-input" {placeholder} bind:value={fields[name]} oninput={type === 'date' ? clearDateError : undefined}></label>
      {/each}
    </div>
    <details class="history-go-filters">
      <summary>{t('nav.goAdditions')}</summary>
      <div class="history-advanced-fields">
        <label>{model.labels.status}<select name="playMethod" class="form-select" bind:value={fields.playMethod}>
          <option value="">{t('common.all')}</option>
          {#each METHODS as method (method)}
            <option value={method}>{playMethod(t, method).label}</option>
          {/each}
        </select></label>
        <label>{model.labels.resolution}<input name="resolution" class="form-input" bind:value={fields.resolution}></label>
        <label>{t('charts.hours')} (UTC)<select name="hour" class="form-select" bind:value={fields.hour}>
          <option value="">{t('common.all')}</option>
          {#each HOURS as hour (hour)}
            <option value={hour}>{hour.padStart(2, '0')}:00</option>
          {/each}
        </select></label>
      </div>
    </details>
  </div>
</form>
