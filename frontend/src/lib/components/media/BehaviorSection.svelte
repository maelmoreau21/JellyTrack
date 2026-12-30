<script lang="ts">
  import Empty from './Empty.svelte';
  import Icon from './Icon.svelte';
  import Section from './Section.svelte';
  import { aggregatedBehavior, observedBehavior } from './behavior';
  import type { MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, item }: { s: MediaServices; item: MediaDetail } = $props();

  const groups = $derived(item.behavior ? aggregatedBehavior(s, item.behavior) : observedBehavior(s, item.telemetry || []));
</script>

<Section {s} title="mediaProfile.behaviorTitle" description={s.t('mediaProfile.behaviorDesc')}>
  <div class="mr-behavior-grid">
    {#each groups as group (group.title)}
      <div>
        <h3>{#if group.icon}<Icon name={group.icon} />{/if}{s.t(group.title)}</h3>
        {#each group.rows as row}
          <div class="mr-list-row">
            <span>{row.label}{#if row.note}<small>{` · ${row.note}`}</small>{/if}</span>
            <strong>{s.count(row.count)}</strong>
          </div>
        {:else}
          <Empty {s} message="mediaProfile.noBehaviorSignals" />
        {/each}
      </div>
    {/each}
  </div>
</Section>
