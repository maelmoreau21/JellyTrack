<script lang="ts">
  // Server buttons: only with several servers, and only once the page has its answer.
  import Icon from './Icon.svelte';
  import { whileShown, type MediaServices } from './services';
  import { untrack } from 'svelte';

  interface Server { id: string; name: string }

  let { s, ready }: { s: MediaServices; ready: boolean } = $props();
  const isShown = whileShown(untrack(() => s.app));

  let servers = $state.raw<Server[]>([]);
  let selected = $state.raw<string[]>([]);
  let failed = $state(false);
  const allSelected = $derived(selected.length === 0);

  $effect(() => {
    if (ready) void load();
  });

  async function load() {
    if (!s.app.State.navigation?.multiServer) return;
    try {
      const data = await s.app.API.getJSON<{ servers?: Server[]; selectedServers?: string[] | null }>('/api/media/server-options');
      if (!isShown()) return;
      const options = data.servers || [];
      if (options.length < 2) return;
      const requested = s.query().get('servers');
      const wanted = requested === 'all' ? [] : requested ? requested.split(',') : data.selectedServers || [];
      selected = wanted.filter(id => options.some(server => server.id === id));
      servers = options;
    } catch (error) {
      if ((error as Error).name !== 'AbortError' && isShown()) failed = true;
    }
  }

  function choose(id: string) {
    const ids = allSelected ? [id] : selected.includes(id) ? selected.filter(value => value !== id) : [...selected, id];
    show(ids);
  }

  function show(ids: string[]) {
    void s.update({ servers: ids.length ? ids.join(',') : 'all', page: '', tracksPage: '', historyPage: '' });
  }
</script>

{#if !failed}
  <div id="mr-server-filter">
    {#if servers.length}
      <div class="mr-server-options" role="group" aria-label={s.t('servers')}>
        <div class="mr-server-buttons">
          <button type="button" class={['mr-server-button', { active: allSelected }]} data-mr-server="all" aria-pressed={allSelected} onclick={() => show([])}>
            <Icon name="all" />{s.t('common.allServers')}
          </button>
          {#each servers as server}
            <button type="button" class={['mr-server-button', { active: selected.includes(server.id) }]} data-mr-server={server.id} aria-pressed={selected.includes(server.id)} onclick={() => choose(server.id)}>
              <Icon name="server" />{server.name}
            </button>
          {/each}
        </div>
      </div>
    {/if}
  </div>
{/if}
