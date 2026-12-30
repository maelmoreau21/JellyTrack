// Events of a media gathered in fifty slices, and by session.
import { readMetadata } from './detail';
import type { MediaServices } from './services';
import type { MediaDetail, TelemetryEvent } from './types';

export const eventTypes = ['stop', 'download', 'pause', 'seek', 'replay', 'speed_change', 'audio_change', 'subtitle_change'];
export const eventColors: Record<string, string> = {
  stop: 'var(--series-8)',
  pause: 'var(--series-4)',
  seek: 'var(--series-2)',
  replay: 'var(--series-6)',
  speed_change: 'var(--series-1)',
  download: 'var(--series-7)',
  audio_change: 'var(--series-5)',
  subtitle_change: 'var(--series-3)',
};
const SLICES = 50;

export const eventTitle = (s: MediaServices, type: string) => s.t(`mediaProfile.timeline_${type}`, {}, type);

export function clock(value: unknown) {
  const seconds = Math.floor(Number(value || 0) / 1000);
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor(seconds % 3600 / 60);
  const rest = String(seconds % 60).padStart(2, '0');
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, '0')}:${rest}` : `${minutes}:${rest}`;
}

const isNumber = (value: unknown) => Number.isFinite(Number(value));
const plainRate = (value: unknown) => String(value).replace(/^x/i, '');
const rateLabel = (value: unknown) => value != null && isNumber(plainRate(value)) ? `x${parseFloat(Number(plainRate(value)).toFixed(2))}` : '';

function trackLabel(side: unknown) {
  if (!side || typeof side !== 'object') return String(side || '-');
  const { language, index, codec } = side as { language?: string; index?: number; codec?: string };
  return `${language || (index != null ? `#${index}` : '')}${codec ? ` (${codec})` : ''}`;
}

/** Positions, speeds or tracks before and after the event. */
export function eventChange(event: TelemetryEvent): string {
  const metadata = readMetadata(event);
  if (!metadata || Array.isArray(metadata)) return '';
  if (['seek', 'replay'].includes(event.eventType) && isNumber(metadata.fromMs) && isNumber(metadata.toMs)) {
    return `${metadata.fromLabel || clock(metadata.fromMs)} -> ${metadata.toLabel || clock(metadata.toMs)}`;
  }
  if (event.eventType === 'speed_change') {
    const from = metadata.fromRateLabel || rateLabel(metadata.fromRate);
    const to = metadata.toRateLabel || rateLabel(metadata.toRate);
    return from && to ? `${from} -> ${to}` : to;
  }
  return metadata.from != null && metadata.to != null ? `${trackLabel(metadata.from)} -> ${trackLabel(metadata.to)}` : '';
}

export function eventTooltip(s: MediaServices, event: TelemetryEvent) {
  const change = eventChange(event);
  return `${eventTitle(s, event.eventType)}${change ? `\n${change}` : ''}\n@ ${clock(event.positionMs)}`;
}

export function timelineEvents(item: MediaDetail) {
  return (item.telemetry || []).filter(event =>
    eventTypes.includes(event.eventType) && event.positionMs != null && isNumber(event.positionMs) && Number(event.positionMs) >= 0);
}

export interface TimelineSession {
  id: string;
  userId?: string | null;
  username?: string | null;
  startedAt?: string | null;
  durationMs?: number | null;
  events: TelemetryEvent[];
}

export function groupSessions(item: MediaDetail, events: TelemetryEvent[]): TimelineSession[] {
  const history = new Map((item.history || []).map(session => [session.id, session]));
  const sessions = new Map<string, TimelineSession>();
  for (const event of events) {
    const known = history.get(event.playbackId);
    const session = sessions.get(event.playbackId) || {
      id: event.playbackId,
      startedAt: known?.startedAt,
      durationMs: known?.durationMs,
      userId: event.userId || known?.userId || event.username,
      username: event.username,
      events: [],
    };
    session.events.push(event);
    sessions.set(event.playbackId, session);
  }
  return [...sessions.values()];
}

export interface Slice { events: TelemetryEvent[]; parts: { type: string; count: number }[]; total: number; tooltip: string }

export function sliceEvents(s: MediaServices, events: TelemetryEvent[], duration: number): Slice[] {
  const slices = Array.from({ length: SLICES }, () => ({ events: [] as TelemetryEvent[], counts: {} as Record<string, number> }));
  for (const event of events) {
    const slice = slices[Math.min(SLICES - 1, Math.floor(Number(event.positionMs) / duration * SLICES))]!;
    slice.events.push(event);
    slice.counts[event.eventType] = (slice.counts[event.eventType] || 0) + Math.max(1, Number(event.count) || 1);
  }
  return slices.map((slice, index) => {
    const parts = eventTypes.filter(type => slice.counts[type]).map(type => ({ type, count: slice.counts[type]! }));
    const range = `${clock(index / SLICES * duration)} - ${clock((index + 1) / SLICES * duration)}`;
    return {
      events: slice.events,
      parts,
      total: parts.reduce((sum, part) => sum + part.count, 0),
      tooltip: [range, ...parts.map(part => `${eventTitle(s, part.type)}: ${part.count}`)].join('\n'),
    };
  });
}

export function sessionTooltip(s: MediaServices, session: TimelineSession) {
  const started = session.startedAt ? `\n${s.date(session.startedAt)}` : '';
  const watched = session.durationMs != null ? `\n${s.ms(session.durationMs)}` : '';
  return `${session.username || s.t('unknown')}${started}${watched} · ${s.tn('count.events', session.events.length)}`;
}
