<script lang="ts">
  // Card of a film, series, album or book. The page of recent additions shows more about each one.
  import Icon from './Icon.svelte';
  import MediaImage from './MediaImage.svelte';
  import { iconFor } from './icons';
  import { isNew, posterShape, qualityBadge, shortDate } from './poster';
  import type { MediaServices } from './services';
  import type { MediaItem } from './types';

  let { s, media, recent = false, badges = true }: { s: MediaServices; media: MediaItem; recent?: boolean; badges?: boolean } = $props();

  const shape = $derived(posterShape(media));
  const quality = $derived(badges ? qualityBadge(s, media) : null);
  const subtitle = $derived(media.artist || media.parentTitle || '');
  const resolution = $derived(media.displayResolution || media.resolution || '');
  const dateAdded = $derived(media.dateAdded || media.createdAt);
  const plays = $derived(s.tn('count.plays', media.plays));
</script>

<a data-link class="mr-poster" href={s.mediaLink(media)}>
  <div class="mr-poster-image mr-{shape}">
    <MediaImage {s} src={s.image(media)} alt={media.title} loading="lazy" fallback={shape === 'square' ? 'music' : 'Movie'} />
    {#if recent}
      {#if isNew(media)}<span class="mr-new badge">{s.t('recent.newBadge')}</span>{/if}
      <span class="mr-kind mr-kind-{media.type} badge"><Icon name={iconFor(media.type)} />{s.type(media.type)}</span>
      <div class="mr-poster-overlay">
        <strong>{media.title}</strong>
        {#if subtitle}<span>{subtitle}</span>{/if}
        <span><Icon name="clock" />{s.date(dateAdded)}</span>
        {#if Number(media.plays) > 0}<span>{plays}</span>{/if}
        <span>{(media.genres || []).slice(0, 3).join(' · ')}</span>
        {#if resolution}<span class="mr-quality badge">{resolution}</span>{/if}
      </div>
    {:else if quality}
      <span class="mr-quality mr-quality-{quality.level} badge" title={quality.hint}>{quality.label}</span>
    {/if}
  </div>
  <strong class="mr-poster-title">{media.title}</strong>
  {#if recent && subtitle}<span class="mr-poster-sub">{subtitle}</span>{/if}
  <!-- Written without spaces: this line is inline text. -->
  <small class="mr-poster-meta">
    {#if recent}
      <Icon name="clock" /><span>{shortDate(s, dateAdded)}{Number(media.plays) > 0 ? ` · ${plays}` : ''}</span>
    {:else}
      <span>{plays}</span>{#if Number(media.watchTimeMs) > 0}<span aria-hidden="true">·</span><span>{s.hours(media.watchTimeMs)}</span>{/if}
    {/if}
  </small>
</a>
