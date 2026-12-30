<script lang="ts">
  // Jellyfin image replaced by an icon when the server has none.
  import Icon from './Icon.svelte';
  import type { IconName } from './icons';
  import type { MediaServices } from './services';

  let { s, src, alt, fallback = 'Movie', inline = false, silent = false, ...rest }: {
    s: MediaServices;
    src: string;
    alt: string;
    fallback?: IconName;
    /** The icon takes the size of the image instead of filling its frame. */
    inline?: boolean;
    /** Hide a missing image without showing an icon. */
    silent?: boolean;
    loading?: 'lazy';
    'data-mr-fallback'?: IconName;
  } = $props();

  let failed = $state(false);
  let size = $state.raw<{ width: number; height: number }>();

  function showFallback(event: Event) {
    if (failed) return;
    const image = event.currentTarget as HTMLImageElement;
    image.hidden = true;
    if (inline) size = { width: image.width || 40, height: image.height || 60 };
    failed = true;
  }
</script>

{#if failed && !silent}
  <span
    class={['mr-image-unavailable', { 'mr-image-inline': inline }]}
    role="img"
    aria-label={alt || s.t('noImage')}
    style:width={size && `${size.width}px`}
    style:height={size && `${size.height}px`}
  ><Icon name={fallback} /></span>
{/if}
<img data-mr-image="" data-mr-image-wired="true" {...rest} {src} {alt} hidden={failed} onerror={showFallback}>
