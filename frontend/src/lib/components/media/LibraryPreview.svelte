<script lang="ts">
  // Most played or last added media of a library.
  import Icon from './Icon.svelte';
  import MediaImage from './MediaImage.svelte';
  import type { IconName } from './icons';
  import type { MediaServices } from './services';
  import type { MediaItem } from './types';

  let { s, media, kind, pending, error, onretry }: {
    s: MediaServices;
    media?: MediaItem | null;
    kind: 'top' | 'added';
    pending: boolean;
    error: string | null;
    onretry: () => void;
  } = $props();

  const top = $derived(kind === 'top');
  const glyph = $derived<IconName>(top ? 'trendingUp' : 'recent');
  const fallback = $derived<IconName>(media && ['Audio', 'Track', 'MusicAlbum'].includes(media.type) ? 'music' : 'Movie');
</script>

{#if error !== null}
  <div class="mr-library-preview">{error}<button type="button" class="btn btn-secondary" onclick={onretry}>{s.t('retry')}</button></div>
{:else if pending}
  <div class="mr-library-preview" aria-busy="true">
    <div class="skeleton u-w-100pct u-h-56px" aria-label={s.t('loading')}></div>
  </div>
{:else if media}
  <div class="mr-library-preview">
    <a data-link href={s.mediaLink(media)}>
      <span class={['mr-library-preview-image', { 'mr-preview-wide': top && media.type === 'Episode' }]}>
        <MediaImage {s} src={s.image(media, 'Primary', 120)} alt={media.title} loading="lazy" {fallback} data-mr-fallback={fallback} />
      </span>
      <div>
        <h3><Icon name={glyph} />{s.t(top ? 'media.topContent' : 'media.lastAdded')}</h3>
        <strong>{media.title}</strong>
        <small>
          {#if top}
            {s.tn('count.plays', media.plays)}
          {:else}
            <Icon name="calendar" />{media.dateAdded ? new Date(media.dateAdded).toLocaleDateString(s.app.State.locale) : '—'}
          {/if}
        </small>
      </div>
    </a>
  </div>
{:else}
  <div class="mr-library-preview mr-library-preview-empty">
    <span class="mr-library-preview-image"><Icon name={glyph} /></span>
    <p>{s.t(top ? 'media.noPlays' : 'media.noContentAdded')}</p>
  </div>
{/if}
