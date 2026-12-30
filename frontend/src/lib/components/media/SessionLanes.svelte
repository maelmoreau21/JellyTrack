<script lang="ts">
  // Events of each session along the media. A mark may stand for several close events.
  import Empty from './Empty.svelte';
  import { eventLabel, sessionLanes, timelineDuration, type EventCluster } from './detail';
  import type { MediaServices } from './services';
  import type { MediaDetail, TelemetryEvent } from './types';

  let { s, item, events, onevents, onsession }: {
    s: MediaServices;
    item: MediaDetail;
    events: TelemetryEvent[];
    /** Without it, a click names the first event of the mark in its tooltip. */
    onevents?: (ids: string[]) => void;
    onsession?: (id: string) => void;
  } = $props();

  const duration = $derived(timelineDuration(item, events));
  const lanes = $derived(sessionLanes(s, events, duration));
  let named = $state.raw<EventCluster[]>([]);

  function select(cluster: EventCluster) {
    if (onevents) onevents(cluster.events.map(event => event.id));
    else named = [...named, cluster];
  }
</script>

{#if lanes.length}
  <div class="mr-lanes">
    {#each lanes as lane (lane.id)}
      <div class="mr-lane">
        <button type="button" class="mr-lane-name" data-session-detail={lane.id} onclick={() => onsession?.(lane.id)}>{lane.username || s.t('unknown')}<small>{lane.id.slice(0, 12)}</small></button>
        <div class="mr-lane-track">
          {#each lane.clusters as cluster (cluster)}
            {const event = $derived(cluster.events[0]!)}
            <button
              type="button"
              class="mr-event mr-event-{event.eventType}"
              style:left="{cluster.percent}%"
              data-event-id={event.id}
              data-event-ids={JSON.stringify(cluster.events.map(row => row.id))}
              title={named.includes(cluster) ? eventLabel(s, event) : cluster.label}
              aria-label={cluster.label}
              onclick={() => select(cluster)}
            >{cluster.events.length > 1 ? cluster.events.length : ''}</button>
          {/each}
        </div>
      </div>
    {/each}
    <div class="mr-timeline-scale">
      <span>0</span>
      <span>{s.ms(duration / 2)}</span>
      <span>{s.ms(duration)}</span>
    </div>
  </div>
{:else}
  <Empty {s} message="mediaProfile.noBehaviorSignals" />
{/if}
