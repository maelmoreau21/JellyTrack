import type { App } from '../../runtime/app';

export interface RecapMedia {
  title?: string;
  type?: string;
  hours?: number;
  plays?: number;
  serverId?: string;
  jellyfinMediaId?: string;
  jellyfinId?: string;
}

export interface RecapUser {
  username?: string;
  hours?: number;
}

export interface RecapResponse {
  topMedia?: RecapMedia[] | null;
  topUsers?: RecapUser[] | null;
  totalHours?: number;
  totalPlays?: number;
  startDate?: string;
  endDate?: string;
  dateRange?: string;
}

export interface Recap {
  media: RecapMedia[];
  users: RecapUser[];
  leader: RecapUser | undefined;
  totalHours: number;
  totalPlays: number;
  dateRange: string;
}

const TYPE_LABELS: Record<string, string> = {
  Movie: 'common.movie',
  Series: 'common.seriesSingular',
  Season: 'common.season',
  Episode: 'common.episode',
  MusicAlbum: 'common.album',
  Audio: 'common.track',
  Track: 'common.track',
  Book: 'common.book',
  AudioBook: 'common.audiobook',
};

export function mediaTypeLabel(app: App, type = ''): string {
  return String(app.I18n.t(TYPE_LABELS[type] ?? '')) || type;
}

export function prepareRecap(data: RecapResponse, locale: string): Recap {
  const media = data.topMedia || [];
  const users = data.topUsers || [];
  const date = (value: string) => new Date(value).toLocaleDateString(locale, { day: '2-digit', month: 'short', year: 'numeric' });
  return {
    media,
    users,
    leader: users[0],
    totalHours: Math.round(Number(data.totalHours) || 0),
    totalPlays: data.totalPlays || 0,
    dateRange: data.startDate && data.endDate ? `${date(data.startDate)} – ${date(data.endDate)}` : data.dateRange || '',
  };
}

/** Address of the poster, or an empty string for a media without a Jellyfin identifier. */
export function posterUrl(item: RecapMedia): string {
  const itemId = item.jellyfinMediaId || item.jellyfinId;
  if (!itemId) return '';
  const params = new URLSearchParams({ itemId, type: 'Primary', maxWidth: '160', fallback: 'none' });
  if (item.serverId) params.set('serverId', item.serverId);
  return '/api/jellyfin/image?' + params;
}
