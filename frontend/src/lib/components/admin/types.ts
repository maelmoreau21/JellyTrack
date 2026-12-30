export interface CleanupMedia {
  id: string;
  title?: string;
  type?: string;
  jellyfinMediaId?: string;
  libraryName?: string;
  resolution?: string;
  duplicateGroup?: string;
  createdAt?: string;
  dateAdded?: string;
  lastPlayed?: string;
  maxCompletion?: number;
  size?: number;
}

export interface CleanupResponse {
  ghostMedia?: CleanupMedia[] | null;
  abandonedMedia?: CleanupMedia[] | null;
  duplicateMedia?: CleanupMedia[] | null;
  staleMoviesRecommendation?: { media?: CleanupMedia[] | null; totalSizeBytes?: number } | null;
  totalRecoverableSizeBytes?: number;
}

export interface SecurityAlert {
  title?: string;
  description?: string;
  type?: string;
  severity?: string;
  timestamp: string;
  metadata?: { username?: string; ipCount?: number; addresses?: string[]; title?: string; userCount?: number };
}

export interface OrphanPlayback {
  mediaTitle?: string;
  username?: string;
  library?: string;
  startedAt?: string;
  durationWatched?: number;
}

export interface HealthEvent {
  source?: string;
  kind?: string;
  message?: string;
  details?: unknown;
  createdAt?: string;
}

export interface HealthServer {
  name?: string;
  isActive?: boolean;
  status?: string;
  latencyMs?: number | null;
  lastConnectedAt?: string | null;
}

export type AnomalyDay = { day: string } & Partial<Record<'cleanupOps' | 'monitorErrors' | 'syncErrors' | 'backupErrors', number>>;

export interface HealthResponse {
  securityAlerts?: SecurityAlert[] | null;
  servers?: HealthServer[] | null;
  status?: { monitor?: { status?: string; lastPollAt?: string | null } };
  counts?: { openPlaybackOrphans?: number };
  anomalyTimeline?: AnomalyDay[] | null;
  orphanPlaybacks?: OrphanPlayback[] | null;
  recentEvents?: HealthEvent[] | null;
  excludedLibraries?: string[] | null;
}

export interface Transport { mode?: string; group?: string }

export interface HeartbeatSample { timestamp: string; intervalSec?: number | null; jitterSec?: number | null }

export interface PluginResponse {
  plugin?: {
    connected?: boolean;
    lastSeen?: string | null;
    serverName?: string | null;
    jellyfinVersion?: string | null;
    version?: string | null;
    schemaVersion?: string | number | null;
    transport?: Transport | null;
  };
  heartbeat?: {
    intervalP50Sec?: number | null;
    intervalP95Sec?: number | null;
    jitterP95Sec?: number | null;
    gapSec?: number | null;
    intervalSeries24h?: HeartbeatSample[] | null;
  };
  ingestion?: {
    successRate24h?: number | null;
    failureCount24h?: number | null;
    unauthorized24h?: number | null;
    rateLimited24h?: number | null;
  };
  streams?: { active?: number | null; transcodes?: number | null; stale?: number | null; avgBitrateKbps?: number | null };
  recentFailures?: { createdAt?: string; action?: string; ipAddress?: string | null }[] | null;
  pluginReportedMetrics?: Record<string, unknown> | null;
  telemetrySettings?: { precisionProfile?: string; playingIntervalSeconds?: number; pausedIntervalSeconds?: number } | null;
  thresholdDefaults?: Thresholds | null;
}

export interface Thresholds {
  gapWarningSec: number;
  gapCriticalSec: number;
  jitterWarningSec: number;
  jitterCriticalSec: number;
}

export interface CompareServer {
  id: string;
  name?: string;
  activeStreams?: number;
  transcodes?: number;
  staleStreams?: number;
  avgBitrateKbps?: number | null;
  plays24h?: number;
  watchHours24h?: number;
  heartbeatGapSec?: number | null;
  healthScore?: number;
}

export interface InventoryServer {
  name?: string;
  url?: string;
  isActive?: boolean;
  mediaCount?: number;
  userCount?: number;
  playsCount?: number;
  activeStreams?: number;
  totalWatchMs?: number;
}

export interface CompareResponse {
  multiServerEnabled?: boolean;
  selectedServerIds?: string[] | null;
  selectableServers?: { id: string; name?: string }[] | null;
  servers?: CompareServer[] | null;
  inventory?: InventoryServer[] | null;
  totals?: { activeStreams?: number; plays24h?: number; watchHours24h?: number; pluginErrors24h?: number } | null;
}
