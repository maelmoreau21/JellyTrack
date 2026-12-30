<script lang="ts">
  // One library: size, content, most played and last added media.
  import Icon from './Icon.svelte';
  import LibraryPreview from './LibraryPreview.svelte';
  import { childContent, libraryContent, libraryDuration, libraryName, ownerName } from './collections';
  import { iconFor, icons } from './icons';
  import type { MediaServices } from './services';
  import type { Library } from './types';

  let { s, library, previewsPending, previewError, onretry }: {
    s: MediaServices;
    library: Library;
    previewsPending: boolean;
    previewError: string | null;
    onretry: () => void;
  } = $props();

  const name = $derived(libraryName(s, library));
  const ownName = $derived(ownerName(library, name));
  const kind = $derived((library.types || []).find(row => Object.hasOwn(icons, row.type))?.type || 'Movie');
  const glyph = $derived(kind === 'Movie' ? 'fileVideo' : kind === 'MusicAlbum' ? 'music' : iconFor(kind, 'library'));
  const link = $derived.by(() => {
    const scopes = (library.scopes || []).map(scope => ({ serverId: scope.serverId, name: scope.name }));
    const servers = [...new Set(scopes.map(scope => scope.serverId))].join(',');
    return s.link('/media/all', { libraryScopes: JSON.stringify(scopes), servers });
  });
</script>

<article class="card mr-library-card mr-library-{kind}">
  <div class="mr-library-title">
    <Icon name={glyph} />
    <div>
      <h3><a data-link href={link}>{name}</a></h3>
      {#if ownName}<small class="badge">{ownName}</small>{/if}
    </div>
    <span class="badge">{s.bytes(library.sizeBytes)}</span>
  </div>
  <div class="mr-library-card-content">
    <div class="mr-library-counts">
      <span><Icon name="package" />{libraryContent(s, library)}</span>
      <span><Icon name="clock" />{libraryDuration(s, library.durationMs)}</span>
    </div>
    {#if library.ignoredCounts?.length}
      <div class="mr-library-child-counts">
        {#each childContent(library) as row (row.type)}
          <span><Icon name={row.type === 'Episode' ? 'fileVideo' : 'music'} />{s.count(row.count)} {s.lower(s.type(row.type))}</span>
        {/each}
      </div>
    {/if}
    <div class="mr-library-previews">
      <LibraryPreview {s} media={library.topItem} kind="top" pending={previewsPending} error={previewError} {onretry} />
      <LibraryPreview {s} media={library.lastAdded} kind="added" pending={previewsPending} error={previewError} {onretry} />
    </div>
  </div>
</article>
