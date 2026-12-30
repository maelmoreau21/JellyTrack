// Fields of the dashboard API answers used by the page.

export interface NamedValue {
  name: string;
  value?: number;
}

export interface TrendPoint {
  time: string;
  totalViews?: number;
  movieVolume?: number;
  seriesVolume?: number;
  musicVolume?: number;
  booksVolume?: number;
  moviePlays?: number;
  seriesPlays?: number;
  musicPlays?: number;
  booksPlays?: number;
}

export interface Breakdown {
  movieViews?: number;
  movieHours?: number;
  seriesViews?: number;
  seriesHours?: number;
  musicViews?: number;
  musicHours?: number;
  booksViews?: number;
  booksHours?: number;
}

export interface HeatmapDay {
  date: string;
  count: number;
}

export interface YearlyHeatmap {
  libraryTypes?: string[];
  dataByType?: Record<string, HeatmapDay[]>;
  heatmapDataByType?: Record<string, HeatmapDay[]>;
}

export interface TopUser {
  id?: string;
  jellyfinUserId?: string;
  username?: string;
  hours?: number;
}

export interface TopMedia {
  id: string;
  serverId: string;
  jellyfinMediaId: string;
  title: string;
  type: string;
  hours: number;
  plays: number;
}

/** GET /api/dashboard */
export interface DashboardData {
  todayPlays?: number;
  todayHours?: number | string;
  todayActiveUsers?: number;
  totalPlays?: number;
  views?: number;
  playsGrowth?: number;
  previousPlays?: number;
  directPlayPercent?: number;
  hoursWatched?: number;
  durationMs?: number;
  hoursGrowth?: number;
  previousHoursWatched?: number;
  currentActiveUsers?: number;
  activeUsersGrowth?: number;
  previousActiveUsers?: number;
  totalUsers?: number;
  users?: number;
  breakdown?: Breakdown;
  serverActivity?: { name?: string; plays?: number; hours?: number }[];
  trendData?: TrendPoint[];
  categoryPieData?: NamedValue[];
  platformChartData?: NamedValue[];
  hourlyChartData?: { hour: string; count?: number; value?: number }[];
  dayOfWeekChartData?: { day?: string; count?: number }[];
  monthlyWatchData?: { month: string; hours: number }[];
  completionData?: NamedValue[];
  clientCategoryData?: { category: string; count?: number }[];
  serverLoadData?: { time: string; peakStreams?: number }[];
  yearlyHeatmap?: YearlyHeatmap;
  topUsers?: TopUser[];
  topMedia?: TopMedia[];
}

export interface TrendingMedia {
  id?: string;
  mediaId?: string;
  jellyfinMediaId?: string;
  serverId?: string;
  title?: string;
  mediaSubtitle?: string;
  currentWeekPlays?: number;
  growthPercent: number;
}

export interface PeakPrediction {
  dayOfWeek: number;
  hour: number;
  predictedSessions: number;
  confidence: number;
}

/** GET /api/predictions */
export interface PredictionsData {
  trendingMedia?: TrendingMedia[];
  peakPredictions?: PeakPrediction[];
}

/** GET /api/heatmap-detail */
export interface DetailSession {
  username?: string;
  mediaTitle?: string;
  durationMin?: number;
  clientName?: string;
  playMethod?: string;
  startedAt?: string;
}

/** One column per day, with `<library>_plays` and `<library>_duration` next to the totals. */
export type DailyRow = { time: string; totalPlays?: number; totalDuration?: number } & Record<string, unknown>;

export interface AbandonedMedia {
  mediaId?: string;
  title?: string;
  fullTitle?: string;
  count?: number;
  completion?: number;
}

/** GET /api/stats/granular */
export interface GranularData {
  heatmapData?: Record<string, number | null | undefined>[];
  dropSegments?: NamedValue[];
  topAbandoned?: AbandonedMedia[];
  collections?: string[];
  dailyData?: DailyRow[];
  hourlyData?: { time: string; plays?: number; duration?: number }[];
  dropOffData?: { time: string; completion?: number }[];
  audioData?: NamedValue[];
  subtitleData?: NamedValue[];
}

export interface RankedMedia {
  title: string;
  plays: number;
  duration: number;
}

export interface CountedName {
  name?: string;
  count: number;
}

/** GET /api/stats/deep */
export interface DeepData {
  categorized?: Partial<Record<'movie' | 'series' | 'album' | 'book', RankedMedia[]>>;
  topGenres?: { name: string; plays: number; duration: number }[];
  topClients?: { clientName?: string; count: number }[];
  topActors?: CountedName[];
  topDirectors?: CountedName[];
  topStudios?: CountedName[];
  audioChartData?: NamedValue[];
  subtitleChartData?: NamedValue[];
  streamMethodsChartData?: NamedValue[];
  resolutionChartData?: NamedValue[];
  applicationChartData?: { name?: string; value?: number; client?: string; device?: string }[];
}

export interface NetworkHour {
  hour?: string;
  time?: string;
  Hour?: string;
  Time?: string;
  DirectPlay?: number;
  directPlay?: number;
  Transcode?: number;
  transcode?: number;
  DirectStream?: number;
  directStream?: number;
}

export interface TranscodedTitle {
  title?: string;
  fullTitle?: string;
  resolution?: string;
  count: number;
  durationMin: number;
  mainReason?: string;
  topClient?: string;
}

/** GET /api/stats/network */
export interface NetworkData {
  stats?: {
    totalSessions: number;
    directPlaySessions: number;
    transcodeSessions: number;
    directStreamSessions: number;
    transcodePercent: number;
    totalTranscodeDuration?: number;
  };
  coupableTable?: TranscodedTitle[];
  hourlyData?: NetworkHour[];
  clientTranscodeData?: { name: string; transcodePercent?: number }[];
}

/** GET /api/geo-stats */
export interface GeoData {
  error?: string;
  message?: string;
  locations?: { kind?: string; city?: string; country?: string; sessions?: number }[];
}

/** GET /api/admin/health */
export interface HealthData {
  status?: {
    monitor?: { status?: string; lastPollAt?: string | null };
    sync?: { lastSuccessAt?: string | null };
    backup?: { lastSuccessAt?: string | null };
  };
  counts?: { openPlaybackOrphans?: number };
  excludedLibraries?: unknown[];
}

export interface LiveStream {
  sessionId?: string;
  serverId?: string;
  serverName?: string;
  serverStatus?: string;
  user?: string;
  username?: string;
  itemId?: string;
  mediaId?: string;
  posterItemId?: string;
  mediaTitle?: string;
  mediaSubtitle?: string;
  mediaType?: string;
  progressPercent?: number;
  playMethod?: string;
  isPaused?: boolean;
  audioCodec?: string;
  audioLanguage?: string;
  subtitleCodec?: string;
  subtitleLanguage?: string;
  versionName?: string;
  seriesName?: string;
  seasonName?: string;
  device?: string;
  clientName?: string;
}

/** GET /api/streams */
export interface StreamsData {
  streams?: LiveStream[];
  totalBandwidthMbps?: number;
  bandwidthKnown?: boolean;
}

export interface ServerOption {
  id?: string;
  jellyfinServerId?: string;
  name?: string;
  url?: string;
}
