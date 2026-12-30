<script lang="ts">
  // Year and media type of the retrospective.
  import { onMount } from 'svelte';
  import { icon, type App } from '../../runtime/app';
  import type { Translate } from './types';

  let { app, t, years, year, filterType, onclose }: {
    app: App;
    t: Translate;
    years: number[];
    year: number;
    filterType: string;
    onclose: () => void;
  } = $props();

  const types = [['general', 'all'], ['Movies', 'moviesLabel'], ['Music', 'musicLabel'], ['TV', 'tv'], ['Books', 'booksLabel']] as const;
  let overlay: HTMLElement;
  let closeButton: HTMLButtonElement;

  onMount(() => closeButton.focus());

  function update(key: 'year' | 'type', value: string) {
    const query = new URLSearchParams(window.location.search);
    if (value === 'general') query.delete(key);
    else query.set(key, value);
    void app.Router.navigate(`${window.location.pathname}?${query}`);
  }

  function keydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.stopPropagation();
      onclose();
    }
    if (event.key !== 'Tab') return;
    const focusable = [...overlay.querySelectorAll<HTMLElement>('button, select')];
    const first = focusable[0]!;
    const last = focusable.at(-1)!;
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }
</script>

<!-- svelte-ignore a11y_interactive_supports_focus -->
<div class="wrapped-config" role="dialog" aria-modal="true" aria-label={t('customize')} bind:this={overlay} onkeydown={keydown}>
  <button class="btn btn-secondary wrapped-config-close" id="wrapped-config-close" aria-label={String(app.I18n.t('common.close'))} bind:this={closeButton} onclick={onclose}>{@html icon('close')}</button>
  <div>
    <h2>{t('customize')}</h2>
    <label for="wrapped-year">{t('year')}</label>
    <select class="form-input" id="wrapped-year" onchange={event => update('year', event.currentTarget.value)}>
      {#each years as value}
        <option {value} selected={value === year}>{value}</option>
      {/each}
    </select>
    <fieldset>
      <legend>{t('type')}</legend>
      <div class="wrapped-type-buttons">
        {#each types as [value, label] (value)}
          <button class="btn {filterType === value ? 'btn-primary' : 'btn-secondary'}" data-wrapped-type={value} aria-pressed={filterType === value} onclick={() => update('type', value)}>{t(label)}</button>
        {/each}
      </div>
    </fieldset>
  </div>
</div>
