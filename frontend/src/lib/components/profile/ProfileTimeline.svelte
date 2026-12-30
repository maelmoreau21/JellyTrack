<script lang="ts">
  // Telemetry of one playback. The session dialog merges nearby events and adds actions.
  import type { App } from '../../runtime/app';
  import { buildTimeline, eventMetadata, isKnownEvent, NEARBY_MS, trackLabel, type TimelinePoint } from '../playback/timeline';
  import type { CountKey, PlaybackItem } from '../playback/types';
  import ProfileBadge from './ProfileBadge.svelte';
  import { clock } from './format';

  let { app, item, inDialog = false }: { app: App; item: PlaybackItem; inDialog?: boolean } = $props();

  const SUMMARY: [counter: CountKey, label: string, event: string][] = [
    ['pauseCount', 'legend.pause', 'pause'], ['audioChanges', 'legend.audio', 'audio_change'], ['subtitleChanges', 'legend.subtitles', 'subtitle_change'],
    ['seekCount', 'label.seek', 'seek'], ['rewatchCount', 'label.replay', 'replay'], ['speedChangeCount', 'label.speed_change', 'speed_change'], ['stopCount', 'stop', 'stop'],
  ];
  const SYMBOLS: Record<string, string> = {
    pause: '⏸', resume: '▶', seek: '⏩', replay: '↶', audio_change: '♫', subtitle_change: 'CC', speed_change: '◴', download: '↓', stop: '■',
  };
  const t = (key: string, fallback = '') => String(app.I18n.t('logs.' + key) || fallback);
  const eventLabel = (type: string) => t('timeline.label.' + type) || t('timeline.label.default', type);
  const symbol = (point: TimelinePoint) => SYMBOLS[point.eventType] || '●';

  const timeline = $derived(buildTimeline(item, inDialog ? NEARBY_MS : 0));
  const otherEvents = $derived(timeline.events.filter(event => !isKnownEvent(event.eventType)).length);

  const jumpURL = (point: TimelinePoint) => '/media/' + encodeURIComponent(String(item.jellyfinMediaId || item.mediaId)) + '?t=' + Math.floor(point.positionMs / 1000);
  const speed = (rate: unknown) => 'x' + Number(String(rate).replace(/^x/i, ''));

  /** What a change event replaced, for example ` · fre → eng`. */
  function change(point: TimelinePoint) {
    const metadata = eventMetadata(point);
    const side = (name: 'from' | 'to'): string | null => {
      const label = metadata[name + 'Label'] || metadata[name + 'Language'] || metadata[name + 'Codec'];
      if (label) return label;
      if (metadata[name + 'Ms'] != null) return clock(metadata[name + 'Ms']);
      if (metadata[name + 'RateLabel']) return metadata[name + 'RateLabel'];
      if (metadata[name + 'Rate'] != null) return speed(metadata[name + 'Rate']);
      return metadata[name] != null ? trackLabel(metadata[name]) : null;
    };
    const from = side('from');
    const to = side('to');
    return from != null || to != null ? ` · ${from ?? '—'} → ${to ?? '—'}` : '';
  }

  async function copyLink(point: TimelinePoint) {
    try { await navigator.clipboard?.writeText(location.origin + jumpURL(point)); } catch { /* The browser refused access to the clipboard. */ }
  }
</script>

<div class="profile-timeline">
  <div class="profile-badges">
    {#each SUMMARY as [counter, label, event] (event)}
      <ProfileBadge text="{t('timeline.' + label)}: {app.Utils.formatNumber(Number(timeline.counts[event] || item[counter]) || 0)}" />
    {/each}
    {#if otherEvents}<ProfileBadge text="{t('timeline.label.default')}: {otherEvents}" />{/if}
  </div>
  <h4>{t('timeline.title')} · {clock(timeline.length)}</h4>
  <div class="profile-timeline-track">
    <div></div>
    <div class="profile-watched-track" style:width="{timeline.watchedPercent}%"></div>
    {#each timeline.points as point}
      <a
        href={jumpURL(point)}
        target="_blank"
        rel="noopener"
        style:left="{point.left}%"
        style:--event-color={point.color}
        title="{eventLabel(point.eventType)} · {clock(point.positionMs)}"
      >{symbol(point)}{#if point.count > 1}<small>{point.count}</small>{/if}</a>
    {/each}
  </div>
  <div class="profile-timeline-ticks">
    {#each [0, 0.25, 0.5, 0.75, 1] as part (part)}
      <span>{clock(timeline.length * part)}</span>
    {/each}
  </div>
  {#if timeline.points.length}
    <div class="profile-event-list">
      {#each timeline.points as point}
        <div>
          <span class="profile-event-icon" style:color={point.color}>{symbol(point)}</span>
          <div>
            <b>{eventLabel(point.eventType)}{point.count > 1 ? ' · ' + point.count : ''}</b>
            <p>{app.Utils.formatDateTime(point.createdAt)}</p>
            <p>{clock(point.positionMs)} · {point.percent}%{change(point)}</p>
            {#if inDialog}
              <div class="profile-event-actions">
                <a class="btn btn-secondary" href={jumpURL(point)} target="_blank" rel="noopener">{t('timeline.action.jump')}</a>
                <button type="button" class="btn btn-secondary" data-copy-jump={jumpURL(point)} onclick={() => copyLink(point)}>{t('timeline.action.copy')}</button>
              </div>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  {:else}
    <p class="profile-caption">{t('noTelemetry')}</p>
  {/if}
</div>
