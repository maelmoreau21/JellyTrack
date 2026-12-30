<script lang="ts">
  // Path to the media, then shortcuts to its artist, series, season or album.
  import Icon from './Icon.svelte';
  import type { MediaServices } from './services';
  import type { MediaDetail, MediaItem } from './types';

  let { s, item, episodeCode }: { s: MediaServices; item: MediaDetail; episodeCode?: string | null } = $props();

  const parents = $derived(item.hierarchy || []);
  const shortcutIcon = (parent: MediaItem) => parent.type === 'Series' ? 'Series' : parent.type === 'Season' ? 'MusicAlbum' : 'music';

  function shortcutLabel(parent: MediaItem) {
    if (parent.type === 'Series') return s.t('mediaProfile.viewSeries', { name: parent.title });
    if (parent.type === 'MusicAlbum') return s.t('mediaProfile.viewAlbum', { name: parent.title });
    return parent.title;
  }
</script>

<nav class="mr-breadcrumb">
  <a data-link href={s.link('/media/collections')}><Icon name="arrowLeft" />{s.t('mediaProfile.library')}</a>
  {#if item.artist}
    <Icon name="chevron" />
    <a data-link href={s.artistLink(item.artist, item.serverId)}>{item.artist}</a>
  {/if}
  {#each parents as parent}
    <Icon name="chevron" />
    <a data-link href={s.mediaLink(parent)}>{parent.title}</a>
  {/each}
  <Icon name="chevron" />
  <span class="mr-breadcrumb-current">{#if episodeCode}<b>{episodeCode}</b>{/if}{item.title}</span>
</nav>
<!-- Without spaces: the style sheet hides this bar with `:empty`. -->
<div class="mr-quick-nav">{#if item.artist}<a data-link class="mr-quick-artist" href={s.artistLink(item.artist, item.serverId)}><Icon name="headphones" />{item.artist}</a>{/if}{#each parents as parent}<a data-link class="mr-quick-{parent.type}" href={s.mediaLink(parent)}><Icon name={shortcutIcon(parent)} />{shortcutLabel(parent)}</a>{/each}</div>
