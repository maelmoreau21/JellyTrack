// What viewers do while playing: passages skipped or replayed, speeds, audio and subtitle changes.
import { readMetadata } from './detail';
import type { IconName } from './icons';
import type { MediaServices } from './services';
import type { Behavior, BehaviorCount, TelemetryEvent } from './types';

export interface BehaviorRow { label: string; note?: string; count: number }
export interface BehaviorGroup { title: string; icon?: IconName; rows: BehaviorRow[] }

const groups = (ranges: BehaviorRow[], speeds: BehaviorRow[], switches: BehaviorRow[]): BehaviorGroup[] => [
  { title: 'mediaProfile.skippedRewatchedTitle', icon: 'fastForward', rows: ranges },
  { title: 'mediaProfile.speedDistribution', icon: 'gauge', rows: speeds },
  { title: 'mediaProfile.audioSubtitleSwitches', icon: 'rotateCcw', rows: switches },
];

/** Totals computed by the server over every session. */
export function aggregatedBehavior(s: MediaServices, behavior: Behavior): BehaviorGroup[] {
  const rows = (items: BehaviorCount[] | null | undefined, withKind = false) => (items || []).map(row => ({
    label: `${withKind ? `${s.t(`mediaProfile.timeline.label.${row.kind}`, {}, row.kind)} · ` : ''}${row.label}`,
    note: row.sessions ? s.tn('count.plays', row.sessions) : undefined,
    count: row.count,
  }));
  return [
    ...groups(rows(behavior.ranges, true), rows(behavior.speeds), rows(behavior.switches)),
    { title: 'mediaProfile.languageSegments', rows: rows(behavior.languageSegments) },
  ];
}

/** The same from the events on the page, when the server sends no totals. */
export function observedBehavior(s: MediaServices, events: TelemetryEvent[]): BehaviorGroup[] {
  const ranges = new Map<string, { label: string; type: string; count: number; sessions: Set<string> }>();
  const speeds = new Map<string, number>();
  const languages = new Map<string, number>();
  for (const event of events) {
    const metadata = readMetadata(event);
    if (!metadata) continue;
    if (['seek', 'replay'].includes(event.eventType) && isNumber(metadata.fromMs) && isNumber(metadata.toMs)) {
      const label = `${s.ms(metadata.fromMs)} → ${s.ms(metadata.toMs)}`;
      const key = `${event.eventType}:${label}`;
      const row = ranges.get(key) || { label, type: event.eventType, count: 0, sessions: new Set() };
      row.count++;
      row.sessions.add(event.playbackId);
      ranges.set(key, row);
    }
    if (event.eventType === 'speed_change') {
      const rate = Number(metadata.playbackRate ?? metadata.rate ?? metadata.speed ?? metadata.newRate);
      if (Number.isFinite(rate) && rate > 0) increment(speeds, `${rate}×`);
    }
    if (['audio_change', 'subtitle_change'].includes(event.eventType)) {
      const language = metadata.language ?? metadata.name ?? metadata.label;
      if (typeof language !== 'string' || !language) continue;
      const codec = metadata.codec ? ` (${metadata.codec})` : '';
      increment(languages, `${s.t(`mediaProfile.timeline.label.${event.eventType}`)} · ${language}${codec}`);
    }
  }
  const mostFrequent = [...ranges.values()].sort((a, b) => b.count - a.count).slice(0, 12).map(row => ({
    label: `${s.t(`mediaProfile.timeline.label.${row.type}`)} · ${row.label} · ${s.tn('count.plays', row.sessions.size)}`,
    count: row.count,
  }));
  return groups(mostFrequent, toRows(speeds), toRows(languages));
}

const isNumber = (value: unknown) => Number.isFinite(Number(value));
const increment = (counts: Map<string, number>, label: string) => counts.set(label, (counts.get(label) || 0) + 1);
const toRows = (counts: Map<string, number>) => Array.from(counts, ([label, count]) => ({ label, count }));
