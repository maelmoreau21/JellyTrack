<script lang="ts">
  import Empty from './Empty.svelte';
  import Section from './Section.svelte';
  import type { MediaServices } from './services';
  import type { Viewer } from './types';

  let { s, viewers }: { s: MediaServices; viewers: Viewer[] } = $props();
</script>

<Section {s} title="mediaProfile.viewers" count={viewers.length} description={s.t('mediaProfile.viewersDesc', { count: viewers.length })}>
  {#if viewers.length}
    <div class="mr-viewers">
      {#each viewers as user}
        <a data-link href={s.profileLink(user)}>
          <strong>{user.username || s.t('unknown')}</strong>
          <span>{s.tn('count.plays', user.plays)}<b>{s.hours(user.watchTimeMs)}</b></span>
        </a>
      {/each}
    </div>
  {:else}
    <Empty {s} message="mediaProfile.noViewers" />
  {/if}
</Section>
