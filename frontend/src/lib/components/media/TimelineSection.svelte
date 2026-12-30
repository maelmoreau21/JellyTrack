<script lang="ts">
  // Timeline of the events, then every session in detail with filters, once opened.
  import EventTimeline from './EventTimeline.svelte';
  import Section from './Section.svelte';
  import SessionLanes from './SessionLanes.svelte';
  import { timelineSessions } from './detail';
  import type { MediaServices } from './services';
  import type { MediaDetail, TelemetryEvent } from './types';

  let { s, item, inHistory, onevents, onmarks, onsession }: {
    s: MediaServices;
    item: MediaDetail;
    inHistory: (id: string) => boolean;
    onevents: (ids: string[]) => void;
    onmarks: (events: TelemetryEvent[]) => void;
    onsession: (id: string) => void;
  } = $props();

  const events = $derived(item.telemetry || []);
  const sessions = $derived(timelineSessions(item));
  const parameter = (name: string) => s.query().get(name);
  /** The lanes are drawn on first opening, and stay. */
  let explored = $state(false);

  // The session dialog describes sessions listed on the page, in the history or in the lanes.
  function openSession(id: string) {
    if (explored || inHistory(id)) onsession(id);
  }
</script>

<Section {s} title="mediaProfile.timelineTitle" description={s.t('mediaProfile.timelineDesc')}>
  <EventTimeline {s} {item} {onmarks} onsession={openSession} />
  <details class="mr-timeline-explorer" ontoggle={event => { if (event.currentTarget.open) explored = true; }}>
    <summary>{s.t('exploreEvents')}</summary>
    <div class="mr-timeline-controls">
      <label for="mr-timeline-user">
        {s.t('mediaProfile.colUser')}
        <select id="mr-timeline-user" class="form-select" onchange={event => s.update({ user: event.currentTarget.value, session: '' })}>
          <option value="">{s.t('mediaProfile.allUsers')}</option>
          {#each item.viewers || [] as user}
            <option value={user.userId ?? ''} selected={parameter('user') === user.userId}>{user.username || s.t('unknown')}</option>
          {/each}
        </select>
      </label>
      <label for="mr-timeline-session">
        {s.t('session')}
        <select id="mr-timeline-session" class="form-select" onchange={event => s.update({ session: event.currentTarget.value })}>
          <option value="">{s.t('allSessions')}</option>
          {#each sessions as session}
            <option value={session.id} selected={parameter('session') === session.id}>{session.username || s.t('unknown')} · {session.startedAt ? s.date(session.startedAt) : session.id.slice(0, 12)}</option>
          {/each}
        </select>
      </label>
    </div>
    {#if Number(item.telemetryTotal) > events.length}
      <p class="mr-notice">{s.t('telemetryLimit', { shown: events.length, total: item.telemetryTotal })}</p>
    {/if}
    {#if explored}
      <SessionLanes {s} {item} {events} {onevents} {onsession} />
    {:else}
      <div class="mr-lazy-session-timeline"></div>
    {/if}
  </details>
</Section>
