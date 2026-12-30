<script lang="ts">
  // Annual retrospective of one user.
  import { onMount, untrack } from 'svelte';
  import { buildDeck } from '../components/wrapped/deck';
  import Player from '../components/wrapped/Player.svelte';
  import type { Deck, Translate, WrappedResponse } from '../components/wrapped/types';
  import type { App } from '../runtime/app';

  const FILTERS: Record<string, string> = { Movies: 'moviesLabel', TV: 'tv', Music: 'musicLabel', Books: 'booksLabel' };

  let { app, userId }: { app: App; userId: string } = $props();
  const { State, I18n, API } = untrack(() => app);
  const signal = State.pageController.signal;
  const t: Translate = (key, params) => String(I18n.t(`wrapped.${key}`, params) || key);

  const search = new URLSearchParams(window.location.search);
  const year = Number(search.get('year')) || new Date().getFullYear();
  const filterType = Object.keys(FILTERS).find(type => type === search.get('type')) ?? 'general';
  const filterLabel = filterType === 'general' ? '' : t(FILTERS[filterType]!);

  let deck = $state.raw<Deck>();
  let failure = $state<string>();

  onMount(async () => {
    try {
      const params = new URLSearchParams({ year: String(year) });
      if (filterType !== 'general') params.set('type', filterType);
      const endpoint = userId === 'me' && search.get('combined') === '1' ? '/api/me/wrapped' : `/api/wrapped/${encodeURIComponent(userId)}`;
      const data = await API.getJSON<WrappedResponse>(`${endpoint}?${params}`);
      if (!signal.aborted) deck = buildDeck(data, year, t);
    } catch (error) {
      if (!signal.aborted) failure = (error as Error).message;
    }
  });
</script>

{#if failure !== undefined}
  <div class="empty-state" role="alert">{failure}</div>
{:else if deck}
  <Player {app} {deck} {t} {userId} {filterType} {filterLabel} />
{:else}
  <div class="skeleton u-h-400px u-maxw-680px u-m-2-auto"></div>
{/if}
