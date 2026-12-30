import type { PlaybackItem } from '../playback/types';

export interface ProfileStats {
  totalHours?: number;
  lastActive?: string | null;
  sessionsCount?: number;
  avgSessionMinutes?: number;
  topGenres?: string | (string | { name: string })[];
  averageCompletion?: number;
  peakDay?: number | null;
  peakHour?: number;
  bestStreak?: number;
  uniqueMovies?: number;
  uniqueEpisodes?: number;
  uniqueAudio?: number;
  favoriteFormat?: string;
  favoriteClient?: string;
  favoriteDevice?: string;
  mostWatched?: { title?: string; sessionsCount?: number; minutes: number } | null;
}

export interface NamedCount { name: string; count: number }
export interface DayCount { day: number; count: number }
export interface HourCount { hour: number; count: number }
export interface CompletionShare { name: string; value: number }
export interface DailyHours { date: string; hours: number }

export interface ProfileCharts {
  hasHistory?: boolean;
  dayOfWeek?: DayCount[];
  hours?: HourCount[];
  genres?: NamedCount[];
  completion?: CompletionShare[];
  favoriteClient?: string;
  directPlayRatio?: number;
  averageBitrateKbps?: number;
}

export interface ProfileHistoryPage { items?: PlaybackItem[]; total?: number; totalPages?: number; page?: number }

/** Answer of /api/users/:id. */
export interface ProfileData {
  id?: string;
  jellyfinUserId?: string;
  serverId?: string;
  username?: string;
  stats?: ProfileStats;
  charts?: ProfileCharts;
  activity30d?: DailyHours[];
  serverActivity?: { name: string; stats?: { sessionsCount?: number; totalHours?: number } }[];
  history?: ProfileHistoryPage;
}

export interface ActiveStream {
  itemId?: string;
  serverId?: string;
  mediaTitle?: string;
  mediaSubtitle?: string;
  clientName?: string;
  deviceName?: string;
  playMethod?: string;
  progressPercent?: number;
  isPaused?: boolean;
}
