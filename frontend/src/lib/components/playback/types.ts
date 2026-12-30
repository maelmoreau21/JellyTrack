export interface TelemetryEvent {
  eventType: string;
  positionMs?: number | null;
  createdAt?: string | null;
  metadata?: unknown;
}

/** One row of the playback history, as sent by /api/history and /api/users/:id. */
export interface PlaybackItem {
  id: string;
  serverId?: string | null;
  serverName?: string | null;
  userId?: string | null;
  username?: string | null;
  mediaId?: string | null;
  jellyfinMediaId?: string | null;
  parentId?: string | null;
  title?: string | null;
  mediaSubtitle?: string | null;
  library?: string | null;
  type?: string | null;
  versionName?: string | null;
  startedAt?: string | null;
  endedAt?: string | null;
  isActuallyActive?: boolean;
  isReconnection?: boolean;
  eventSource?: string | null;
  playMethod?: string | null;
  clientName?: string | null;
  deviceName?: string | null;
  ipAddress?: string | null;
  city?: string | null;
  country?: string | null;
  resolution?: string | null;
  audioBitrateKbps?: number | null;
  videoCodec?: string | null;
  audioCodec?: string | null;
  audioLanguage?: string | null;
  subtitleCodec?: string | null;
  subtitleLanguage?: string | null;
  durationMs?: number | null;
  mediaDurationMs?: number | null;
  pauseCount?: number | null;
  audioChanges?: number | null;
  subtitleChanges?: number | null;
  seekCount?: number | null;
  rewatchCount?: number | null;
  speedChangeCount?: number | null;
  stopCount?: number | null;
  anomalyFlags?: string[] | null;
  telemetryEvents?: TelemetryEvent[] | null;
}

export type CountKey = 'pauseCount' | 'audioChanges' | 'subtitleChanges' | 'seekCount' | 'rewatchCount' | 'speedChangeCount' | 'stopCount';
