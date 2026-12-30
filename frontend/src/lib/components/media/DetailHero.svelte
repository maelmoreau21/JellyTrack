<script lang="ts">
  // Poster and main facts. The poster keeps its state when the media provider completes the record.
  import Icon from './Icon.svelte';
  import MediaImage from './MediaImage.svelte';
  import { isMusic } from './detail';
  import type { MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, item, pending, onperson }: {
    s: MediaServices;
    item: MediaDetail;
    pending: boolean;
    onperson: (name: string) => void;
  } = $props();

  const music = $derived(isMusic(item.type));
  const resolution = $derived(item.displayResolution || item.resolution);
  let rotating = $state(false);
  let rotatedAt = $state(0);
  const poster = $derived(`${s.image(item, 'Primary', 480)}${rotatedAt ? `&t=${rotatedAt}` : ''}`);

  async function rotatePoster() {
    rotating = true;
    try {
      await s.app.API.postJSON(`/api/media/${encodeURIComponent(item.id)}/poster-rotator/rotate`, {});
      rotatedAt = Date.now();
      s.app.Toast.success(s.t('mediaProfile.posterRotateSuccess'));
    } catch (error) {
      s.app.Toast.error((error as Error).message);
    } finally {
      rotating = false;
    }
  }
</script>

{#snippet people(label: string, names: string[])}
  <p>{s.t(label)}: {#each names as name, index}{index ? ', ' : ''}<button type="button" class="mr-person-inline" data-person={name} onclick={() => onperson(name)}>{name}</button>{/each}</p>
{/snippet}

<section class={['card mr-media-hero', { 'mr-wide-hero': item.hasBackdrop, 'mr-music-hero': music, 'mr-episode-hero': item.type === 'Episode' }]}>
  {#key item}
    {#if item.hasBackdrop}<img class="mr-backdrop" src={s.image(item, 'Backdrop', 1440)} alt="">{/if}
  {/key}
  <div class="mr-hero-poster">
    <MediaImage {s} src={poster} alt={item.title} fallback={music ? 'music' : 'Movie'} />
    {#if s.app.State.user?.isAdmin}
      <button
        id="mr-rotate"
        class="btn btn-secondary btn-sm"
        type="button"
        title={s.t('mediaProfile.posterRotate')}
        aria-label={s.t('mediaProfile.posterRotate')}
        disabled={pending || rotating}
        onclick={rotatePoster}
      ><Icon name="rotatePoster" /></button>
    {/if}
  </div>
  {#key item}
    <div class="mr-hero-copy">
      {#if item.hasLogo}
        <img class="mr-logo" src={s.image(item, 'Logo', 500)} alt={item.title}>
      {:else}
        <h1>{item.title}</h1>
      {/if}
      <div class="mr-hero-badges">
        <span class="badge">{s.type(item.type)}</span>
        {#if item.episodeCode}<span class="badge">{item.episodeCode}</span>{/if}
        {#if resolution}<span class="badge">{resolution}</span>{/if}
        {#if item.versions && item.versions.length > 1}<span class="badge">{s.tn('count.versions', item.versions.length)}</span>{/if}
        {#if item.year}<span class="badge">{item.year}</span>{/if}
      </div>
      {#if item.artist}
        <p class="mr-music-credits">
          <a data-link href={s.artistLink(item.artist, item.serverId)}><Icon name="headphones" />{item.artist}</a>
          {#if music && item.parentTitle}<span><Icon name="MusicAlbum" />{item.parentTitle}</span>{/if}
        </p>
      {/if}
      {#if item.parentTitle}<p>{item.parentTitle}</p>{/if}
      <div class="mr-genre-links">
        {#each item.genres || [] as genre}<a data-link class="badge" href={s.link('/media/all', { genre })}>{genre}</a>{/each}
      </div>
      {#if item.overview}<p>{item.overview}</p>{/if}
      <p>{item.server || ''}{item.durationMs ? ` · ${s.ms(item.durationMs)}` : ''}{item.sizeBytes ? ` · ${s.bytes(item.sizeBytes)}` : ''}</p>
      {#if item.directors?.length}{@render people('directors', item.directors)}{/if}
      {#if !item.metadataAvailable?.peopleRoles && item.actors?.length}{@render people('actors', item.actors)}{/if}
    </div>
  {/key}
</section>
