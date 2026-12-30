<script lang="ts">
  // Dialogs of the detail page: events behind a mark, and one session.
  import Icon from './Icon.svelte';
  import SessionLanes from './SessionLanes.svelte';
  import { eventName, readMetadata, type TelemetryField } from './detail';
  import { clock, eventChange, eventTitle } from './timeline';
  import type { MediaServices } from './services';
  import type { MediaDetail, Session, TelemetryEvent } from './types';

  let { s, item, fields }: { s: MediaServices; item: MediaDetail; fields: TelemetryField[] } = $props();

  let events = $state.raw<TelemetryEvent[]>([]);
  let session = $state.raw<Session | undefined>();
  const telemetry = $derived(item.telemetry || []);

  function showEvents(body: typeof eventList) {
    s.app.Modal.showAction({
      title: s.tn('count.events', events.length),
      body,
      confirmText: s.t('close'),
      cancelText: s.t('close'),
    });
  }

  export function openEvents(ids: string[]) {
    events = telemetry.filter(event => ids.includes(event.id));
    showEvents(eventList);
  }

  export function openMarks(marks: TelemetryEvent[]) {
    events = marks;
    showEvents(markList);
  }

  export function openSession(id: string) {
    session = (item.history || []).find(row => row.id === id);
    events = telemetry.filter(event => event.playbackId === id);
    s.app.Modal.showAction({
      title: s.t('mediaProfile.sessionDetail'),
      body: sessionDetail,
      confirmText: s.t('session'),
      cancelText: s.t('close'),
      onConfirm: () => s.update({ session: id }),
    });
  }
</script>

{#snippet eventList()}
  {#each events as event}
    {const metadata = $derived(readMetadata(event) || {})}
    <article class="mr-event-detail">
      <h3>{eventName(s, event.eventType)}</h3>
      <p>{event.username} · {s.ms(event.positionMs)}</p>
      <p>{s.date(event.createdAt)}</p>
      {#if metadata.fromMs != null && metadata.toMs != null}<p>{s.ms(metadata.fromMs)} → {s.ms(metadata.toMs)}</p>{/if}
      {#if metadata.toRate}<p>{metadata.toRate}×</p>{/if}
    </article>
  {/each}
{/snippet}

{#snippet markList()}
  {#each events as event}
    {const change = $derived(eventChange(event))}
    <article class="mr-event-detail">
      <h3>{eventTitle(s, event.eventType)}</h3>
      <p>{event.username || s.t('unknown')} · {clock(event.positionMs)}</p>
      {#if event.createdAt}<p>{s.date(event.createdAt)}</p>{/if}
      {#if change}<p>{change}</p>{/if}
    </article>
  {/each}
{/snippet}

{#snippet sessionDetail()}
  <p>{session?.username || events[0]?.username || s.t('unknown')}{session ? ` · ${s.date(session.startedAt)} · ${s.ms(session.durationMs)}` : ''}</p>
  {#if session}
    <div class="mr-telemetry-summary">
      {#each fields as { field, title, icon } (field)}
        <div>
          <span><Icon name={icon} />{s.t(title)}</span>
          <strong>{s.count(session[field])}</strong>
        </div>
      {/each}
    </div>
  {/if}
  <SessionLanes {s} {item} {events} />
{/snippet}
