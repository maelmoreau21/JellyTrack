<script lang="ts">
  // Telemetry of one playback. The session dialog merges nearby events and adds actions.
  import type { App } from '../../runtime/app';
  import Badge from '../playback/Badge.svelte';
  import { buildTimeline, eventMetadata, NEARBY_MS, positive, trackLabel, type TimelinePoint } from '../playback/timeline';
  import type { CountKey, PlaybackItem, TelemetryEvent } from '../playback/types';
  import { mediaLink, stamp } from './format';

  let { app, item, inDialog = false }: { app: App; item: PlaybackItem; inDialog?: boolean } = $props();

  const SUMMARY: [event: string, counter: CountKey][] = [
    ['pause', 'pauseCount'], ['audio_change', 'audioChanges'], ['subtitle_change', 'subtitleChanges'], ['seek', 'seekCount'],
    ['replay', 'rewatchCount'], ['speed_change', 'speedChangeCount'], ['stop', 'stopCount'],
  ];
  const t = (key: string, fallback = '') => String(app.I18n.t(key) || fallback);
  const eventLabel = (type: string) => t('logs.timeline.label.' + type) || t('logs.timeline.label.default', type);

  const timeline = $derived(buildTimeline(item, inDialog ? NEARBY_MS : 0));
  /** Answer shown on a copy button once used, by point. */
  let copied = $state<Record<number, string>>({});

  function jumpURL(point: TimelinePoint) {
    const link = mediaLink(item);
    return link + (link.includes('?') ? '&' : '?') + 't=' + Math.floor(point.positionMs / 1000);
  }

  /** What a change event replaced, for example ` · fre → eng`. */
  function change(event: TelemetryEvent) {
    const metadata = eventMetadata(event);
    const side = (label: unknown, milliseconds: unknown, rate: unknown, track: unknown) =>
      label || (milliseconds != null ? stamp(positive(milliseconds)) : rate != null ? 'x' + rate : track);
    const from = side(metadata.fromLabel, metadata.fromMs, metadata.fromRate, metadata.from);
    const to = side(metadata.toLabel, metadata.toMs, metadata.toRate, metadata.to);
    return from != null || to != null ? ` · ${trackLabel(from)} → ${trackLabel(to)}` : '';
  }

  async function copyLink(point: TimelinePoint, index: number) {
    try {
      await navigator.clipboard.writeText(location.origin + jumpURL(point));
      copied[index] = t('common.copied');
    } catch (error) {
      copied[index] = t('common.error') + ': ' + (error as Error).message;
    }
  }
</script>

<div class="history-timeline">
  <div class="history-chips">
    {#each SUMMARY as [event, counter] (event)}
      <Badge text="{eventLabel(event)}: {timeline.counts[event] || positive(item[counter])}" />
    {/each}
  </div>
  <h4>{t('logs.timeline.title')} · {stamp(timeline.length)}</h4>
  <div class="history-timeline-track">
    <div class="history-watched-track" style:width="{timeline.watchedPercent}%"></div>
    {#each timeline.points as point}
      <a
        href={jumpURL(point)}
        target="_blank"
        rel="noopener"
        style:left="{point.left}%"
        style:--event-color={point.color}
        title="{eventLabel(point.eventType)} · {stamp(point.positionMs)}"
      >{#if point.count > 1}<small>{point.count}</small>{/if}</a>
    {/each}
  </div>
  <div class="history-timeline-ticks">
    {#each [0, 0.25, 0.5, 0.75, 1] as part (part)}
      <span>{stamp(timeline.length * part)}</span>
    {/each}
  </div>
  {#if timeline.points.length}
    <div class="history-event-list">
      {#each timeline.points as point, index}
        <div>
          <span class="history-event-icon" style:color={point.color}>●</span>
          <div>
            <b>{eventLabel(point.eventType)}{point.count > 1 ? ' · ' + point.count : ''}</b>
            <p>{app.Utils.formatDateTime(point.createdAt)}</p>
            <p>{stamp(point.positionMs)} · {point.percent}%{point.entries.map(change).join('')}</p>
            {#if inDialog}
              <div class="page-actions">
                <a href={jumpURL(point)} target="_blank" rel="noopener" class="btn btn-secondary btn-sm">{t('logs.timeline.action.jump')}</a>
                <button type="button" data-copy={jumpURL(point)} class="btn btn-secondary btn-sm" onclick={() => copyLink(point, index)}>{copied[index] ?? t('logs.timeline.action.copy')}</button>
              </div>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {:else}
    <p class="text-muted-foreground">{t('logs.timeline.noEvents')}</p>
  {/if}
</div>
