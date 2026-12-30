<script lang="ts">
  // Unused, abandoned and duplicate media, with their filters and exports.
  import { onMount } from 'svelte';
  import ActionButton from './ActionButton.svelte';
  import { KINDS, type CleanupView, type Kind } from './cleanup.svelte';
  import CleanupTable from './CleanupTable.svelte';
  import type { Admin, Tone } from './context';
  import { glyph } from './icons';
  import Tabs from './Tabs.svelte';

  let { admin, view, onkind, ondelete, onretry }: {
    admin: Admin;
    view: CleanupView;
    onkind: (kind: Kind) => void;
    ondelete: () => void;
    onretry: () => void;
  } = $props();

  let search = $state<HTMLInputElement>();
  const { t, bytes } = $derived(admin);
  const suggestions = $derived(view.suggestions);
  // Every medium found, as on the card of the health page: the table says what its filters hide.
  const counts = $derived(Object.fromEntries(KINDS.map(kind => [kind, view.all(kind).length])) as Record<Kind, number>);
  const periods = $derived([
    ['all', t('timeRange.allTime')],
    ['30d', t('timeRange.last30d')],
    ['90d', t('timeRange.90d')],
    ['180d', t('ui.n180Days')],
    ['365d', t('ui.n365Days')],
  ]);

  function update(change: () => void) {
    change();
    admin.redraw();
  }

  function filter(event: Event & { currentTarget: HTMLInputElement }) {
    const { value, selectionStart } = event.currentTarget;
    update(() => {
      view.query = value;
      view.caret = selectionStart ?? value.length;
      view.firstPages();
    });
  }

  // The field was built again with the page: typing goes on where it was.
  onMount(() => {
    if (view.caret === undefined) return;
    search?.focus();
    search?.setSelectionRange(view.caret, view.caret);
    view.caret = undefined;
  });
</script>

{#snippet metric(title: string, value: string | number, icon: string, tone: Tone | 'ar-cleanup-estimate')}
  <article class="ar-cleanup-metric {tone}">
    <span class="ar-cleanup-icon">{@html glyph(icon)}</span>
    <div><h3>{title}</h3><strong>{value}</strong></div>
  </article>
{/snippet}

{#if !view.data}
  <div class="ar-empty" role={view.error ? 'alert' : 'status'}>
    {view.error || t('common.loading')}{#if view.error}<ActionButton action="cleanup-retry" label={t('common.refresh')} onclick={onretry} />{/if}
  </div>
{:else}
  <div class="ar-cleanup-metrics">
    {@render metric(t('ui.estimatedReclaimableSpace'), bytes(view.data.totalRecoverableSizeBytes), 'drive', 'ar-cleanup-estimate')}
    {@render metric(t('cleanup.ghostMedia'), counts.ghosts, 'ghost', 'ar-red')}
    {@render metric(t('cleanup.abandonedMedia'), counts.abandoned, 'heartCrack', 'ar-amber')}
    {@render metric(t('ui.duplicatesDetected'), counts.duplicates, 'copy', 'ar-blue')}
  </div>
  <Tabs
    name="cleanup"
    selected={view.kind}
    onselect={onkind}
    tabs={[
      { key: 'ghosts', label: t('cleanup.ghostMedia'), icon: 'ghost', count: counts.ghosts },
      { key: 'abandoned', label: t('cleanup.abandonedMedia'), icon: 'heartCrack', count: counts.abandoned },
      { key: 'duplicates', label: t('ui.duplicates'), icon: 'copy', count: counts.duplicates },
    ]}
  />
  <div id="ar-cleanup-panel" role="tabpanel" aria-labelledby="ar-cleanup-{view.kind}">
    {#if suggestions.length && !view.dismissed}
      <aside class="ar-recommendation">
        <div>
          <!-- No space between the glyph and the title. -->
          {@html glyph('sparkles')}<h3>{t('cleanup.staleMoviesRecommendationTitle')}</h3>
          <p>{admin.tn('count.staleMovies', suggestions.length, { size: bytes(view.data.staleMoviesRecommendation?.totalSizeBytes) })}</p>
        </div>
        <div class="ar-actions">
          <ActionButton action="smart-review" label={t('cleanup.reviewStaleMoviesAction')} onclick={() => update(() => view.reviewSuggestions())} />
          <ActionButton action="smart-delete" label={t('cleanup.deleteStaleMoviesAction')} onclick={ondelete} />
          <ActionButton action="smart-dismiss" label={t('cleanup.dismissSuggestionAction')} onclick={() => update(() => { view.dismissed = true; })} />
        </div>
      </aside>
    {/if}
    {#if view.smart}
      <div class="ar-smart">{t('cleanup.staleMoviesFilterActive')}<ActionButton action="smart-close" label={t('common.close')} onclick={() => update(() => { view.smart = false; })} /></div>
    {/if}
    <div class="ar-toolbar ar-cleanup-toolbar">
      <label class="ar-search">{@html glyph('search')}<input data-ar-field="query" aria-label={t('common.search')} type="search" value={view.query} placeholder={t('common.searchPlaceholder')} bind:this={search} oninput={filter}></label>
      <label>
        <span class="ar-visually-hidden">{t('timeRange.period')}</span>
        <select
          data-ar-field="period"
          onchange={event => {
            const { value } = event.currentTarget;
            update(() => {
              view.period = value;
              view.firstPages();
            });
          }}
        >
          {#each periods as [value, label] (value)}
            <option {value} selected={view.period === value}>{label}</option>
          {/each}
        </select>
      </label>
      <label>
        <span class="ar-visually-hidden">{t('ui.perPage')}</span>
        <select
          data-ar-field="size"
          onchange={event => {
            const { value } = event.currentTarget;
            update(() => {
              view.size = Number(value);
              view.firstPages();
            });
          }}
        >
          {#each [25, 50, 100] as value (value)}
            <option {value} selected={view.size === value}>{value}</option>
          {/each}
        </select>
      </label>
      <ActionButton action="export-csv" icon="download" label="CSV" onclick={() => view.export('csv')} />
      <ActionButton action="export-json" icon="download" label="JSON" onclick={() => view.export('json')} />
    </div>
    <CleanupTable {admin} {view} {update} />
  </div>
{/if}
