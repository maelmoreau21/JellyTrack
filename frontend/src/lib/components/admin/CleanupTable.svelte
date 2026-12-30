<script lang="ts">
  // Media of the selected kind: type filters, table and pagination.
  import { percent } from '../../runtime/styles';
  import ActionButton from './ActionButton.svelte';
  import Badge from './Badge.svelte';
  import type { CleanupView, Kind } from './cleanup.svelte';
  import { number, type Admin } from './context';
  import DataTable from './DataTable.svelte';
  import { glyph } from './icons';
  import type { CleanupMedia } from './types';

  let { admin, view, update }: { admin: Admin; view: CleanupView; update: (change: () => void) => void } = $props();
  const { t, bytes } = $derived(admin);
  const c = (key: string) => t('cleanup.' + key);

  const FILTERS: Record<Kind, [type: string, label: string][]> = {
    ghosts: [['all', 'allFilter'], ['Movie', 'moviesFilter'], ['Series', 'seriesFilter'], ['MusicAlbum', 'albumsFilter']],
    abandoned: [['all', 'allFilter'], ['Movie', 'moviesFilter'], ['Episode', 'episodesFilter'], ['Audio', 'musicFilter']],
    duplicates: [['all', 'allFilter'], ['Movie', 'moviesFilter'], ['Series', 'seriesFilter']],
  };
  const TYPES: Record<string, { label: string; icon: string }> = {
    Movie: { label: 'movieType', icon: 'film' },
    Series: { label: 'seriesType', icon: 'tv' },
    MusicAlbum: { label: 'albumType', icon: 'music' },
    Episode: { label: 'episodeType', icon: 'tv' },
    Audio: { label: 'trackType', icon: 'music' },
  };
  const UNKNOWN_TYPE = { label: 'colType', icon: 'film' };

  const kind = $derived(view.kind);
  const rows = $derived(view.rows(kind));
  const totalPages = $derived(Math.max(1, Math.ceil(rows.length / view.size)));
  const page = $derived(Math.min(view.pages[kind], totalPages));
  const shown = $derived(rows.slice((page - 1) * view.size, page * view.size));

  const hidden = $derived(view.hidden(kind));

  const texts = $derived({
    ghosts: {
      title: c('ghostMedia'),
      description: c('ghostDesc'),
      headers: [c('colAdded')],
      empty: c(view.smart ? 'noSuggestedStaleMovies' : 'noGhosts'),
    },
    abandoned: {
      title: c('abandonedMedia'),
      description: c('abandonedDesc'),
      headers: [c('colMaxCompletion'), c('colLastAttempt')],
      empty: c('noAbandoned'),
    },
    duplicates: {
      title: t('ui.duplicatesDetected'),
      description: t('ui.mediaPresentInMultipleCopiesOrDifferent'),
      headers: [t('logs.colResolution'), t('nav.library'), t('logs.system.size')],
      empty: t('ui.noDuplicatesDetectedYourMediaLibraryIs'),
    },
  }[kind]);

  const countOfType = (type: string) => view.matching(kind).filter(media => media.type === type).length;
  const progressLabel = (completion: number) => c(completion < 10 ? 'skipped' : completion < 25 ? 'tried' : completion < 50 ? 'halfWay' : 'almost');

  function goTo(target: number) {
    update(() => { view.pages[kind] = target; });
  }
</script>

{#snippet mediaRow(media: CleanupMedia)}
  {const type = $derived(TYPES[media.type ?? ''] ?? UNKNOWN_TYPE)}
  <td class="ar-media-title">{@html glyph(type.icon)}<span>{media.title}{#if kind === 'duplicates'}<small>{media.duplicateGroup}</small>{/if}</span></td>
  <td><Badge value={c(type.label)} /></td>
  {#if kind === 'ghosts'}
    <td title={admin.date(media.dateAdded || media.createdAt)}>{admin.relative(media.dateAdded || media.createdAt)}</td>
  {:else if kind === 'abandoned'}
    {const completion = $derived(number(media.maxCompletion))}
    <td>
      <div class="ar-progress"><span style:width={percent(Math.min(100, Math.max(0, completion)))}></span></div>
      <small>{Math.round(completion)}% · {progressLabel(completion)}</small>
    </td>
    <td title={admin.date(media.lastPlayed)}>{admin.relative(media.lastPlayed)}</td>
  {:else}
    <td>{media.resolution || t('common.unknown')}</td>
    <td>{media.libraryName || '—'}</td>
    <td>{bytes(media.size)}</td>
  {/if}
{/snippet}

<section class="ar-panel ar-cleanup-results ar-cleanup-{kind}">
  <header><h2>{texts.title}</h2><p>{texts.description}</p></header>
  <div class="ar-filter-row">
    <div class="ar-type-filters">
      {#each FILTERS[kind] as [type, label] (type)}
        <button
          type="button"
          data-ar-type={type}
          aria-pressed={view.types[kind] === type}
          onclick={() => update(() => {
            view.types[kind] = type;
            view.pages[kind] = 1;
          })}
        >{c(label)}{type === 'all' ? '' : ` (${countOfType(type)})`}</button>
      {/each}
    </div>
    {#if kind === 'abandoned'}
      <label>
        <span class="ar-visually-hidden">{c('sortBy')}</span>
        <select
          data-ar-field="sort"
          onchange={event => {
            const { value } = event.currentTarget;
            update(() => {
              view.sort = value;
              view.pages.abandoned = 1;
            });
          }}
        >
          <option value="completion" selected={view.sort === 'completion'}>{c('sortByCompletion')}</option>
          <option value="last" selected={view.sort === 'last'}>{c('sortByLastAttempt')}</option>
        </select>
      </label>
    {/if}
  </div>
  {#if hidden && !view.smart && (view.filtered(kind) || !rows.length)}
    <div class="ar-smart" role="status">
      {admin.tn('count.hiddenByFilters', hidden)}
      <ActionButton action="show-all" label={t('dashboard.showAll')} onclick={() => update(() => view.showAll(kind))} />
    </div>
  {/if}
  <DataTable headers={[c('colTitle'), c('colType'), ...texts.headers]} rows={shown} row={mediaRow} empty={hidden && !view.smart ? t('ui.noResultsForTheseFilters') : texts.empty} />
  <footer class="ar-pagination">
    <span>{rows.length ? (page - 1) * view.size + 1 : 0}–{Math.min(page * view.size, rows.length)} / {rows.length}</span>
    <div>
      <ActionButton action="previous" icon="chevronLeft" label={t('common.previous')} disabled={page === 1} onclick={() => goTo(page - 1)} />
      <span>{t('common.page')} {page}/{totalPages}</span>
      <ActionButton action="next" icon="chevronRight" label={t('common.next')} disabled={page === totalPages} onclick={() => goTo(page + 1)} />
    </div>
  </footer>
</section>
