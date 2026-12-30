export interface RankedItem {
  title?: string;
  serverId?: string;
  seconds?: number | null;
  hours?: number;
}

export interface Category {
  totalSeconds?: number;
  topMedia?: RankedItem[];
}

export interface WrappedResponse {
  year?: number;
  username?: string;
  multiServer?: boolean;
  accounts?: { serverId: string; serverName?: string }[] | null;
  availableYears?: number[];
  totalSeconds?: number;
  totalPlays?: number;
  peakDay?: number | null;
  peakHour?: number | null;
  peakHourSessions?: number | null;
  hourCounts?: number[] | null;
  monthlyHours?: { name: string; hours?: number }[] | null;
  topDevice?: string;
  topGenres?: { name: string; count?: number }[] | null;
  topMedia?: RankedItem[];
  topMovies?: RankedItem[];
  topSeries?: RankedItem[];
  topTracks?: RankedItem[];
  topMusic?: RankedItem[];
  topArtists?: RankedItem[];
  topAlbums?: RankedItem[];
  categories?: Record<string, Category | undefined>;
}

/** What a slide shows under its title. */
export type SlideContent =
  | { kind: 'intro' }
  | { kind: 'total' }
  | { kind: 'days' }
  | { kind: 'months' }
  | { kind: 'peak' }
  | { kind: 'device' }
  | { kind: 'genres' }
  | { kind: 'day' }
  | { kind: 'ranking'; items: RankedItem[] | undefined }
  | { kind: 'category'; category: Category; label: string }
  | { kind: 'share' };

export interface Slide {
  title: string;
  subtitle: string;
  icon: string;
  theme: string;
  content: SlideContent;
}

export interface Deck {
  data: WrappedResponse;
  year: number;
  hours: number;
  dayLabel: string;
  peakHour: string;
  topGenre: string;
  slides: Slide[];
}

export type Translate = (key: string, params?: Record<string, string | number>) => string;
