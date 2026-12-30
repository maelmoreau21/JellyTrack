// Shapes of the answers read by the media pages. The server leaves most fields null when unknown.
type Text = string | null;
type Amount = number | null;

export interface MediaRef {
  id: string;
  serverId?: Text;
  jellyfinMediaId?: Text;
}

export interface MediaItem extends MediaRef {
  title: string;
  type: string;
  artist?: Text;
  parentId?: Text;
  parentTitle?: Text;
  displayResolution?: Text;
  resolution?: Text;
  bitrateKbps?: Amount;
  directPlayPercent?: Amount;
  plays?: Amount;
  watchTimeMs?: Amount;
  durationMs?: Amount;
  dateAdded?: Text;
  createdAt?: Text;
  genres?: string[] | null;
}

export interface CatalogueResult {
  items: MediaItem[];
  total: number;
  offset: number;
  limit: number;
  showLibraryMediaBadges?: boolean;
}

export interface TypeCount {
  type: string;
  count: Amount;
}

export interface Library {
  key?: Text;
  name: string;
  scopes?: { name: string; server?: Text; serverId: string }[] | null;
  types?: TypeCount[] | null;
  ignoredCounts?: TypeCount[] | null;
  totalItems?: Amount;
  sizeBytes?: Amount;
  durationMs?: Amount;
  topItem?: MediaItem | null;
  lastAdded?: MediaItem | null;
}

export interface CollectionsResult {
  collections?: Library[] | null;
  totals?: { sizeBytes?: Amount; items?: Amount; durationMs?: Amount } | null;
}

/** A film, series or track, or a person when only `name` is known. */
export interface RankedRow extends Partial<MediaItem> {
  name?: string;
}

export type PopularResult = Record<string, RankedRow[] | null | undefined>;

export interface BingeRow {
  seriesId: string;
  seriesTitle: string;
  totalBingeSessions?: Amount;
  avgEpisodesPerSession?: Amount;
  maxEpisodesInSingleRun?: Amount;
  totalHoursBunged?: Amount;
  topBingerUsername?: Text;
}

export interface BingeStats {
  allBingedSeries?: BingeRow[] | null;
  totalBingeSessionsMonth?: Amount;
}

export interface Taste {
  acquisitionSuggestions?: { kind: string; name: string; hours?: Amount; plays?: Amount; scorePercent?: Amount }[] | null;
  topGenres?: { name: string; hours?: Amount; totalHours?: Amount; percentage?: Amount }[] | null;
}

export interface NamedCount {
  name: string;
  count?: Amount;
}

export interface AnalysisResult {
  totalMedia?: Amount;
  uniqueGenres?: Amount;
  averageDurationMs: number;
  quality?: NamedCount[] | null;
  libraries?: NamedCount[] | null;
  genres?: NamedCount[] | null;
  binge?: BingeStats | null;
  taste?: Taste | null;
}

export type DeepStats = Record<string, NamedCount[] | null | undefined>;

export interface ArtistResult {
  name: string;
  albums: MediaItem[];
  tracks: MediaItem[];
  stats?: { tracks?: Amount; plays?: Amount; watchTimeMs?: Amount } | null;
  tracksPage: number;
  tracksPages: number;
  tracksLimit: number;
}

export interface TelemetryEvent {
  id: string;
  eventType: string;
  playbackId: string;
  positionMs?: Amount;
  userId?: Text;
  username?: Text;
  createdAt?: Text;
  count?: Amount;
  metadata?: unknown;
}

export interface Session extends Record<string, unknown> {
  id: string;
  userId?: Text;
  username?: Text;
  startedAt?: Text;
  durationMs?: Amount;
  playMethod?: Text;
  audioLanguage?: Text;
  audioCodec?: Text;
  subtitleLanguage?: Text;
  maxPlaybackRate?: Amount;
}

export interface BehaviorCount {
  label: string;
  count: number;
  kind?: string;
  sessions?: number;
}

export interface Behavior {
  ranges?: BehaviorCount[] | null;
  speeds?: BehaviorCount[] | null;
  switches?: BehaviorCount[] | null;
  languageSegments?: BehaviorCount[] | null;
}

export interface LanguageCount {
  language?: Text;
  codec?: Text;
  count?: Amount;
}

export interface Viewer {
  userId?: Text;
  username?: Text;
  plays?: Amount;
  watchTimeMs?: Amount;
}

export interface Marker {
  key: string;
  positionMs: number;
}

/** What the media provider adds after the local record. */
export interface ProviderDetail {
  metadataAvailable?: { peopleRoles?: boolean } | null;
  metadataSource?: Text;
  overview?: Text;
  year?: number | string | null;
  hasLogo?: boolean;
  hasBackdrop?: boolean;
  episodeCode?: Text;
  people?: { id?: Text; name: string; role?: Text; type?: Text; hasImage?: boolean }[] | null;
  versions?: { name?: Text; container?: Text; size?: Amount; video?: Text; audio?: Text }[] | null;
  markers?: Marker[] | null;
}

export interface MediaDetail extends MediaItem, ProviderDetail {
  server?: Text;
  sizeBytes?: Amount;
  directors?: string[] | null;
  actors?: string[] | null;
  hierarchy?: MediaItem[] | null;
  children?: MediaItem[] | null;
  availableServers?: { mediaId: string; serverId: string; name: string }[] | null;
  totalDurationMs?: Amount;
  totalPlays?: Amount;
  behavior?: Behavior | null;
  viewers?: Viewer[] | null;
  audioDistribution?: LanguageCount[] | null;
  subtitleDistribution?: LanguageCount[] | null;
  completion?: { percent: number; count: number }[] | null;
  counterTimeline?: Record<string, unknown>[] | null;
  telemetry?: TelemetryEvent[] | null;
  telemetryTotal?: Amount;
  history?: Session[] | null;
  historyPage: number;
  historyPages: number;
}
