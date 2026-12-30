<script lang="ts">
  // Dialog listing the media of a person or studio.
  import Empty from './Empty.svelte';
  import MediaImage from './MediaImage.svelte';
  import type { MediaServices } from './services';
  import type { MediaItem } from './types';

  let { s }: { s: MediaServices } = $props();

  let items = $state.raw<MediaItem[] | null>(null);
  let failure = $state('');
  let latest = 0;

  export async function open(name: string) {
    const { Modal, Router, API } = s.app;
    const request = ++latest;
    items = null;
    failure = '';
    Modal.showAction({
      title: name,
      body: results,
      confirmText: s.t('viewAll'),
      cancelText: s.t('close'),
      onConfirm: () => { void Router.navigate(s.link('/media/all', { q: name })); },
    });
    document.getElementById('action-modal-close')?.focus();
    try {
      const params = new URLSearchParams({ q: name, limit: '10', servers: s.query().get('servers') || 'all' });
      const answer = await API.getJSON<{ items: MediaItem[] }>(`/api/media?${params}`);
      // Nothing to fill in once the dialog is closed.
      if (request === latest && Modal.isOpen) items = answer.items;
    } catch (error) {
      if (request === latest && (error as Error).name !== 'AbortError') failure = `${s.t('error')}: ${(error as Error).message}`;
    }
  }
</script>

{#snippet results()}
  <div id="mr-person-results" aria-live="polite">
    {#if failure}
      {failure}
    {:else if !items}
      {s.t('loading')}
    {:else if items.length}
      <div class="mr-search-results">
        {#each items as item}
          <a data-link href={s.mediaLink(item)}>
            <MediaImage {s} src={s.image(item, 'Primary', 100)} alt={item.title} inline />
            <span>{item.title}<small>{s.type(item.type)}</small></span>
          </a>
        {/each}
      </div>
    {:else}
      <Empty {s} />
    {/if}
  </div>
{/snippet}
