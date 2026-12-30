<script lang="ts">
  // Seasons of a series, episodes of a season or tracks of an album.
  import MediaImage from './MediaImage.svelte';
  import MediaTable from './MediaTable.svelte';
  import Section from './Section.svelte';
  import { sortedChildren } from './detail';
  import type { MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, item }: { s: MediaServices; item: MediaDetail } = $props();

  const children = $derived(sortedChildren(s, item));
  const album = $derived(item.type === 'MusicAlbum');
  const kind = $derived(item.type === 'Series' ? 'seasons' : item.type === 'Season' ? 'episodes' : 'tracks');
  const columns = $derived<[string][]>([
    ['#'],
    ['mediaProfile.colTitle'],
    ['mediaProfile.colType'],
    ...(album ? [] : [['mediaProfile.colResolution'] as [string]]),
    ['mediaProfile.colSessions'],
    ['mediaProfile.colTotalTime'],
  ]);
</script>

{#if children.length}
  <Section {s} title={`mediaProfile.${kind}`} count={children.length} description={s.t(`mediaProfile.${kind}Desc`, { count: children.length })}>
    <MediaTable {s} {columns} rows={children}>
      {#snippet row(child, index)}
        {const fallback = $derived(['Audio', 'Track'].includes(child.type) ? 'music' : 'Movie')}
        <tr>
          <td>{index + 1}</td>
          <td>
            <a data-link class="mr-child-title" href={s.mediaLink(child)}>
              <span class="mr-child-image"><MediaImage {s} src={s.image(child, 'Primary', 64)} alt={child.title} loading="lazy" {fallback} data-mr-fallback={fallback} /></span>
              <span>{child.title}</span>
            </a>
          </td>
          <td><span class="badge">{s.type(child.type)}</span></td>
          {#if !album}<td>{['Series', 'Season'].includes(child.type) ? '—' : child.displayResolution || child.resolution || '—'}</td>{/if}
          <td>{s.count(child.plays)}</td>
          <td>{s.ms(child.watchTimeMs)}</td>
        </tr>
      {/snippet}
    </MediaTable>
  </Section>
{/if}
