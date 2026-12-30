<script lang="ts">
  // Events by position in the media, filtered by type and viewer, then one line per session.
  import { flushSync, untrack } from 'svelte';
  import Empty from './Empty.svelte';
  import { clock, eventColors, eventTooltip, eventTypes, groupSessions, sessionTooltip, sliceEvents, timelineEvents } from './timeline';
  import { eventName } from './detail';
  import type { MediaServices } from './services';
  import type { MediaDetail, TelemetryEvent } from './types';

  let { s, item, onmarks, onsession }: {
    s: MediaServices;
    item: MediaDetail;
    onmarks: (events: TelemetryEvent[]) => void;
    onsession: (id: string) => void;
  } = $props();

  const duration = $derived(Number(item.durationMs || 0));
  const events = $derived(timelineEvents(item));
  const sessions = $derived(groupSessions(item, events));
  const users = $derived([...new Map(sessions.map(session => [session.userId, session.username]))]);
  let types = $state.raw(untrack(() => eventTypes));
  let selectedUser = $state.raw('all');
  const slices = $derived(sliceEvents(s, events.filter(event => types.includes(event.eventType)), duration));
  const highest = $derived(Math.max(0, ...slices.map(slice => slice.total)));
  const rows = $derived(sessions.filter(session => selectedUser === 'all' || String(session.userId) === selectedUser));

  const noTooltip = { text: '', hidden: true, left: undefined as string | undefined, top: undefined as string | undefined };
  let tooltip = $state.raw(noTooltip);
  let tooltipElement = $state.raw<HTMLElement>();
  /** Changes with the filters: the lists start again from the top. */
  let version = $state.raw({});

  function filtersChanged() {
    version = {};
    tooltip = noTooltip;
  }

  function toggle(type: string, button: HTMLButtonElement) {
    types = types.includes(type) ? types.filter(value => value !== type) : [...types, type];
    filtersChanged();
    button.focus();
  }

  function selectUser(user: string) {
    selectedUser = user;
    filtersChanged();
  }

  function openMarks(marks: TelemetryEvent[]) {
    if (marks.length) onmarks(marks);
  }

  function showTooltip(event: Event) {
    const target = (event.target as Element).closest<HTMLElement>('[data-hist-events],[data-hist-session]');
    if (!target?.title || !tooltipElement) return;
    const box = target.getBoundingClientRect();
    tooltip = { ...tooltip, text: target.title, hidden: false };
    flushSync();
    tooltip = {
      ...tooltip,
      left: `${Math.max(8, Math.min(window.innerWidth - 250, box.left))}px`,
      top: `${Math.max(8, box.top - tooltipElement.offsetHeight - 8)}px`,
    };
  }

  function hideTooltip() {
    tooltip = { ...tooltip, hidden: true };
  }
</script>

<!-- The tooltip only repeats the title of the button under the pointer or focus. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="mr-historical-timeline"
  aria-label={s.t('mediaProfile.timelineTitle')}
  onpointerover={showTooltip}
  onfocusin={showTooltip}
  onpointerout={hideTooltip}
  onfocusout={hideTooltip}
>
  {#if !(duration > 0) || !events.length}
    <Empty {s} message="mediaProfile.noDataSmall" />
  {:else}
    <div class="mr-hist-filters">
      {#key selectedUser}
        <div>
          {#each eventTypes as type (type)}
            <button type="button" data-hist-type={type} aria-pressed={types.includes(type)} onclick={event => toggle(type, event.currentTarget)}><i style:background={eventColors[type]}></i>{eventName(s, type)}</button>
          {/each}
        </div>
        {#if users.length > 1}
          <select class="form-select" data-hist-user="" aria-label={s.t('mediaProfile.colUser')} onchange={event => selectUser(event.currentTarget.value)}>
            <option value="all">{s.t('mediaProfile.allUsers')}</option>
            {#each users as [id, name] (id)}
              <option value={id ?? ''} selected={String(id) === selectedUser}>{name || s.t('unknown')}</option>
            {/each}
          </select>
        {/if}
      {/key}
    </div>
    {#key version}
      <div class="mr-hist-chart">
        <div class="mr-hist-grid"><i></i><i></i><i></i></div>
        <div class="mr-hist-bars">
          {#each slices as slice}
            <button
              type="button"
              class="mr-hist-bucket"
              data-hist-events={JSON.stringify(slice.events.map(event => event.id))}
              data-count={slice.total}
              title={slice.tooltip}
              aria-label={slice.tooltip}
              onclick={() => openMarks(slice.events)}
            >
              <span class="mr-hist-stack" style:height="{highest ? slice.total / highest * 100 : 0}%" style:min-height="{slice.total ? 4 : 0}px">
                {#each slice.parts as part (part.type)}
                  <i class="u-minh-2px" data-type={part.type} data-count={part.count} style:background={eventColors[part.type]} style:height="{part.count / slice.total * 100}%"></i>
                {/each}
              </span>
            </button>
          {/each}
        </div>
        <div class="mr-hist-axis-track"></div>
        <div class="mr-hist-axis">
          {#each [0, .25, .5, .75, 1] as ratio}<span>{clock(duration * ratio)}</span>{/each}
        </div>
      </div>
      {#if rows.length}
        <div class="mr-hist-session-section">
          <h3>
            <span>{s.t('mediaProfile.sessionDetail')} ({rows.length})</span>
            <small>{s.t('eventPositionsByUser')}</small>
          </h3>
          <div class="mr-hist-sessions">
            {#each rows.slice(0, 30) as session (session.id)}
              <div class="mr-hist-session" data-user={session.userId ?? ''}>
                <button type="button" class="mr-hist-session-name" data-hist-session={session.id} title={sessionTooltip(s, session)} onclick={() => onsession(session.id)}>{session.username || s.t('unknown')}</button>
                <div class="mr-hist-session-track">
                  {#if session.durationMs != null}<span class="mr-hist-watched" style:width="{Math.min(100, Number(session.durationMs) / duration * 100)}%"></span>{/if}
                  {#each session.events.filter(event => types.includes(event.eventType)) as event}
                    {const label = $derived(eventTooltip(s, event))}
                    <button
                      type="button"
                      class="mr-hist-mark"
                      style:left="{Math.min(100, Number(event.positionMs) / duration * 100)}%"
                      style:background={eventColors[event.eventType]}
                      data-type={event.eventType}
                      data-hist-events={JSON.stringify([event.id])}
                      title={label}
                      aria-label={label}
                      onclick={() => openMarks([event])}
                    ></button>
                  {/each}
                </div>
                <span class="mr-hist-watched-time">{session.durationMs != null ? s.ms(session.durationMs) : '—'}</span>
              </div>
            {/each}
          </div>
        </div>
      {/if}
    {/key}
    <div class="mr-hist-tooltip" role="tooltip" hidden={tooltip.hidden} style:left={tooltip.left} style:top={tooltip.top} bind:this={tooltipElement}>{tooltip.text}</div>
  {/if}
</div>
