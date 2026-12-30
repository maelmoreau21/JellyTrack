<script lang="ts">
  // Albums and tracks of one artist.
  import { onMount, untrack } from 'svelte';
  import Empty from './Empty.svelte';
  import MediaImage from './MediaImage.svelte';
  import MediaTable from './MediaTable.svelte';
  import MediaTabs from '../MediaTabs.svelte';
  import Pager from './Pager.svelte';
  import Poster from './Poster.svelte';
  import Section from './Section.svelte';
  import Stat from './Stat.svelte';
  import { whileShown, type MediaServices } from './services';
  import type { ArtistResult } from './types';

  let { s, encodedName, onfailure }: { s: MediaServices; encodedName: string; onfailure: (reason: unknown) => void } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let result = $state.raw<ArtistResult | null>(null);
  const cover = $derived(result?.albums?.[0]);
  const stats = $derived(result?.stats || {});

  onMount(async () => {
    try {
      const name = encodeURIComponent(decodeURIComponent(encodedName));
      const answer = await s.app.API.getJSON<ArtistResult>(`/api/media/artist/${name}?${s.query()}`);
      if (isShown()) result = answer;
    } catch (reason) {
      onfailure(reason);
    }
  });
</script>

<MediaTabs app={s.app} />
{#if !result}
  <div class="skeleton mr-loading"></div>
{:else}
  <nav class="mr-breadcrumb">
    <a data-link href={s.link('/media/all')}>{s.t('media.allMedia')}</a>
    <span>›</span>
    <span>{result.name}</span>
  </nav>
  <section class="card mr-artist-hero">
    {#if cover}
      <div class="mr-artist-image"><MediaImage {s} src={s.image(cover)} alt={result.name} fallback="person" /></div>
    {/if}
    <div>
      <span class="badge">{s.t('artist')}</span>
      <h1>{result.name}</h1>
      <p class="mr-artist-summary">{s.count(result.albums?.length)} {s.t('albums')} · {s.count(stats.tracks)} {s.t('tracks')}</p>
    </div>
  </section>
  <div class="mr-stats mr-stats-four">
    <Stat {s} label="albums" value={s.count(result.albums?.length)} />
    <Stat {s} label="tracks" value={s.count(stats.tracks)} />
    <Stat {s} label="mediaProfile.viewsTitle" value={s.count(stats.plays)} />
    <Stat {s} label="listened" value={s.hours(stats.watchTimeMs)} />
  </div>
  <Section {s} title="albums">
    {#if result.albums.length}
      <div class="mr-grid">
        {#each result.albums as album}<Poster {s} media={album} />{/each}
      </div>
    {:else}
      <Empty {s} />
    {/if}
  </Section>
  <Section {s} title="tracks">
    <div class="mr-track-controls">
      <label for="mr-tracks-limit">
        {s.t('tracksPerPage')}
        <select class="form-select" id="mr-tracks-limit" onchange={event => s.update({ tracksLimit: event.currentTarget.value, tracksPage: '' })}>
          {#each [25, 50] as limit}<option value={String(limit)} selected={result.tracksLimit === limit}>{limit}</option>{/each}
        </select>
      </label>
    </div>
    <MediaTable
      {s}
      columns={[['mediaProfile.colTitle'], ['album'], ['duration'], ['mediaProfile.colSessions'], ['mediaProfile.colTotalTime']]}
      rows={result.tracks}
    >
      {#snippet row(track)}
        <tr>
          <td><a data-link href={s.mediaLink(track)}>{track.title}</a></td>
          <td>
            {#if track.parentId}
              <a data-link href={s.mediaLink({ id: track.parentId, serverId: track.serverId })}>{track.parentTitle || s.t('unknown')}</a>
            {:else}
              {s.t('unknown')}
            {/if}
          </td>
          <td>{s.ms(track.durationMs)}</td>
          <td>{s.count(track.plays)}</td>
          <td>{s.ms(track.watchTimeMs)}</td>
        </tr>
      {/snippet}
    </MediaTable>
    <Pager {s} page={result.tracksPage} pages={result.tracksPages} parameter="tracksPage" />
  </Section>
{/if}
