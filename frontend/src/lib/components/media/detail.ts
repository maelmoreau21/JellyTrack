// Fields and calculations of the detail page.
import type { IconName } from './icons';
import type { MediaServices } from './services';
import type { Marker, MediaDetail, MediaItem, ProviderDetail, Session, TelemetryEvent } from './types';

export const isMusic = (type: string) => ['MusicAlbum', 'Audio', 'Track'].includes(type);

export interface TelemetryField { field: string; title: string; icon: IconName }

export function telemetryFields(music: boolean): TelemetryField[] {
  const fields: TelemetryField[] = [
    { field: 'pauseCount', title: 'mediaProfile.pausesLabel', icon: 'pause' },
    { field: 'seekCount', title: 'mediaProfile.skippedPassages', icon: 'fastForward' },
    { field: 'rewatchCount', title: 'mediaProfile.replayedPassages', icon: 'rotateCcw' },
    { field: 'speedChangeCount', title: 'mediaProfile.speedChanges', icon: 'gauge' },
  ];
  if (music) return fields;
  return [
    ...fields,
    { field: 'audioChanges', title: 'mediaProfile.audioChanges', icon: 'headphones' },
    { field: 'subtitleChanges', title: 'mediaProfile.subtitleChanges', icon: 'languages' },
  ];
}

const providerFields = ['metadataAvailable', 'metadataSource', 'overview', 'year', 'hasLogo', 'hasBackdrop', 'episodeCode', 'people', 'versions', 'markers'] as const;

/** Parameters of the page, without those that choose a part of the record. */
export function detailQuery(s: MediaServices) {
  const params = s.query();
  params.delete('metadata');
  params.delete('part');
  return params;
}

/** The local record completed with what the media provider knows. */
export function withProviderDetail(item: MediaDetail, metadata: ProviderDetail): MediaDetail {
  const known = providerFields.filter(field => Object.hasOwn(metadata, field)).map(field => [field, metadata[field]]);
  return { ...item, ...Object.fromEntries(known) };
}

export function sortedChildren(s: MediaServices, item: MediaDetail): MediaItem[] {
  return (item.children || []).slice().sort((a, b) =>
    a.type.localeCompare(b.type) || a.title.localeCompare(b.title, s.app.State.locale, { numeric: true }));
}

export function completionRows(item: MediaDetail) {
  return Array.from({ length: 10 }, (_, index) => ({
    label: `${index * 10}–${index * 10 + 10}%`,
    count: Number((item.completion || []).find(row => Number(row.percent) === index * 10)?.count || 0),
  }));
}

export function visibleMarkers(markers: Marker[] | null | undefined, durationMs: unknown) {
  return (markers || []).filter(marker => Number(marker.positionMs) <= Number(durationMs));
}

/** Sessions of the timeline filter: those of the history page, and those behind the events shown. */
export function timelineSessions(item: MediaDetail): Session[] {
  const events = (item.telemetry || []).map(event => ({ id: event.playbackId, username: event.username }));
  return [...new Map([...(item.history || []), ...events].map(session => [session.id, session])).values()];
}

export interface EventCluster { percent: number; events: TelemetryEvent[]; label: string }
export interface Lane { id: string; username?: string | null; clusters: EventCluster[] }

export const timelineDuration = (item: MediaDetail, events: TelemetryEvent[]) =>
  Number(item.durationMs) || Math.max(1, ...events.map(event => Number(event.positionMs) || 0));

/** One lane per session. Events too close to be told apart share a mark. */
export function sessionLanes(s: MediaServices, events: TelemetryEvent[], duration: number): Lane[] {
  const sessions = new Map<string, TelemetryEvent[]>();
  for (const event of events) sessions.set(event.playbackId, [...(sessions.get(event.playbackId) || []), event]);
  return Array.from(sessions, ([id, rows]) => ({ id, username: rows[0]!.username, clusters: clusterEvents(s, rows, duration) }));
}

function clusterEvents(s: MediaServices, events: TelemetryEvent[], duration: number): EventCluster[] {
  const clusters: { percent: number; events: TelemetryEvent[] }[] = [];
  for (const event of events.slice().sort((a, b) => Number(a.positionMs) - Number(b.positionMs))) {
    const percent = Math.max(0, Math.min(100, Number(event.positionMs) / duration * 100));
    const last = clusters.at(-1);
    if (last && percent - last.percent < 6) last.events.push(event);
    else clusters.push({ percent, events: [event] });
  }
  return clusters.map(cluster => ({ ...cluster, label: cluster.events.map(event => eventLabel(s, event)).join(' / ') }));
}

export const eventName = (s: MediaServices, type: string) => s.t(`mediaProfile.timeline.label.${type}`, {}, type);
export const eventLabel = (s: MediaServices, event: TelemetryEvent) => `${eventName(s, event.eventType)} · ${s.ms(event.positionMs)}`;

export function readMetadata(event: TelemetryEvent): Record<string, any> | null {
  try {
    const metadata = typeof event.metadata === 'string' ? JSON.parse(event.metadata) : event.metadata;
    return metadata && typeof metadata === 'object' ? metadata : null;
  } catch {
    return null;
  }
}
