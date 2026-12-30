import type { Deck, RankedItem, Slide, SlideContent, Translate, WrappedResponse } from './types';

const DAYS = ['sunday', 'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday'];

const CATEGORIES = [
  { key: 'movies', prefix: 'movies', icon: 'film', theme: 'red' },
  { key: 'series', prefix: 'episodes', icon: 'tv', theme: 'blue' },
  { key: 'music', prefix: 'music', icon: 'music', theme: 'green' },
  { key: 'books', prefix: 'books', icon: 'book', theme: 'yellow' },
];

export const itemSeconds = (item: RankedItem) => Number(item.seconds ?? Number(item.hours || 0) * 3600);

/** The slides that apply to this user, in presentation order. */
export function buildDeck(data: WrappedResponse, requestedYear: number, t: Translate): Deck {
  const hours = Math.round((Number(data.totalSeconds) || 0) / 3600);
  const year = data.year || requestedYear;
  const slides: Slide[] = [];
  const add = (title: string, subtitle: string, icon: string, theme: string, content: SlideContent) => slides.push({ title, subtitle, icon, theme, content });
  const ranking = (name: string, icon: string, theme: string, items: RankedItem[] | undefined) =>
    add(t(name + 'Title'), t(name + 'Subtitle'), icon, theme, { kind: 'ranking', items });

  add(`JellyTrack Wrapped ${year}`, t('introSubtitle', { username: data.username! }), 'play', 'purple', { kind: 'intro' });
  add(t('totalTimeTitle'), t('totalTimeSubtitle'), 'clock', 'emerald', { kind: 'total' });
  if (hours >= 24) {
    add(t('totalTimeDays', { days: Math.floor(hours / 24), hours: hours % 24 }), t('totalTimeDaysDesc'), 'date', 'cyan', { kind: 'days' });
  }
  add(t('monthlyTitle'), t('monthlySubtitle'), 'chart', 'fuchsia', { kind: 'months' });
  add(t('peakTitle'), t('peakSubtitle'), 'trending', 'orange', { kind: 'peak' });
  if (data.topDevice && data.topDevice !== 'N/A') {
    add(t('topDevice'), t('topDeviceDesc', { device: data.topDevice }), 'headphones', 'amber', { kind: 'device' });
  }
  add(t('genresTitle'), t('genresSubtitle'), 'star', 'rose', { kind: 'genres' });
  add(t('dayTitle'), t('daySubtitle'), 'date', 'amber', { kind: 'day' });

  ranking('pantheon', 'star', 'indigo', data.topMedia || data.topMovies);
  if (data.topSeries?.length) ranking('binge', 'tv', 'blue', data.topSeries);
  if (data.topTracks?.length || data.topMusic?.length) ranking('tracks', 'music', 'emerald', data.topTracks || data.topMusic);
  if (data.topArtists?.length) ranking('artists', 'headphones', 'violet', data.topArtists);
  if (data.topAlbums?.length) ranking('albums', 'star', 'rose', data.topAlbums);
  for (const { key, prefix, icon, theme } of CATEGORIES) {
    const category = data.categories?.[key];
    if (!category || !(category.totalSeconds! > 0)) continue;
    add(t(prefix + 'Title'), t(prefix + 'Subtitle'), icon, theme, { kind: 'category', category, label: t(prefix + 'Label') });
  }
  add(t('shareTitle'), t('shareSubtitle'), 'share', 'share', { kind: 'share' });

  return {
    data,
    year,
    hours,
    dayLabel: t(DAYS[data.peakDay ?? 0]!),
    peakHour: data.totalPlays! > 0 ? `${data.peakHour ?? 0}h` : '—',
    topGenre: data.topGenres?.[0]?.name || t('unknown'),
    slides,
  };
}
