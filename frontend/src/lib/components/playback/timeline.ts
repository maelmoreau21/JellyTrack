// Telemetry events of a playback placed on its timeline.
import type { PlaybackItem, TelemetryEvent } from './types';

export interface PositionedEvent extends TelemetryEvent { positionMs: number }
export interface TimelinePoint extends PositionedEvent {
  /** Events merged into this point. */
  entries: PositionedEvent[];
  count: number;
  color: string;
  /** Place on the track, kept inside its edges. */
  left: number;
  percent: number;
}
export interface Timeline {
  length: number;
  watchedPercent: number;
  events: PositionedEvent[];
  counts: Record<string, number>;
  points: TimelinePoint[];
}

export const NEARBY_MS = 1500;
/** The first type present represents a group of events. */
const PRIORITY = ['pause', 'audio_change', 'subtitle_change', 'seek', 'replay', 'speed_change', 'stop'];
const COLORS: Record<string, string> = {
  pause: 'var(--series-4)', audio_change: 'var(--series-5)', subtitle_change: 'var(--series-3)', seek: 'var(--series-2)',
  replay: 'var(--series-6)', speed_change: 'var(--series-1)', download: 'var(--series-7)', stop: 'var(--series-8)',
};

export const positive = (value: unknown): number => Math.max(0, Number(value) || 0);
export const isKnownEvent = (type: string): boolean => PRIORITY.includes(type);

/** Some players report ticks instead of milliseconds: bring those positions back inside the media. */
function position(event: TelemetryEvent, runtime: number): PositionedEvent {
  const reported = positive(event.positionMs);
  const positionMs = runtime && reported > runtime ? Math.min(runtime, Math.floor(reported / 10000)) : reported;
  return { ...event, positionMs };
}

/** `groupMs` merges the events of the same interval; 0 merges only identical positions. */
export function buildTimeline(item: PlaybackItem, groupMs = 0): Timeline {
  const runtime = positive(item.mediaDurationMs);
  const watched = positive(item.durationMs);
  const events = (item.telemetryEvents || []).map(event => position(event, runtime)).sort((a, b) => a.positionMs - b.positionMs);
  const length = runtime || Math.max(watched, ...events.map(event => event.positionMs), 1);

  const groups = new Map<number, PositionedEvent[]>();
  const counts: Record<string, number> = {};
  for (const event of events) {
    const bucket = groupMs ? Math.floor(event.positionMs / groupMs) : event.positionMs;
    const group = groups.get(bucket);
    if (group) group.push(event);
    else groups.set(bucket, [event]);
    counts[event.eventType] = (counts[event.eventType] || 0) + 1;
  }

  const points = [...groups.values()].map(entries => {
    const type = PRIORITY.find(known => entries.some(event => event.eventType === known));
    const representative = entries.find(event => event.eventType === type) || entries[0]!;
    const positionMs = Math.floor(entries.reduce((sum, event) => sum + event.positionMs, 0) / entries.length);
    const percent = positionMs / length * 100;
    return {
      ...representative,
      positionMs,
      entries,
      count: entries.length,
      color: COLORS[representative.eventType] || 'var(--muted-foreground)',
      left: Math.max(1, Math.min(99, percent)),
      percent: Math.round(percent),
    };
  });
  return { length, watchedPercent: Math.min(100, watched / length * 100), events, counts, points };
}

/** Event details, stored as an object or as JSON text. */
export function eventMetadata(event: TelemetryEvent): Record<string, any> {
  let metadata = event.metadata;
  if (typeof metadata === 'string') {
    try { metadata = JSON.parse(metadata); } catch { return {}; }
  }
  return metadata && typeof metadata === 'object' ? metadata : {};
}

/** One side of a track change: a label, or a described audio or subtitle track. */
export function trackLabel(value: any): string {
  if (value == null) return '—';
  if (typeof value !== 'object') return String(value);
  const name = value.language || (value.index != null ? '#' + value.index : '—');
  return name + (value.codec ? ` (${value.codec})` : '');
}
