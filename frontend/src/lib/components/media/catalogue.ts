// Categories and sorting of the catalogue, read from and written to the address.
import type { IconName } from './icons';

export interface Category { id: string; label: string; icon: IconName }

const movies: Category = { id: 'Movie', label: 'common.movies', icon: 'Movie' };
const series: Category = { id: 'Series', label: 'common.series', icon: 'Series' };
const music: Category = { id: 'MusicAlbum', label: 'common.music', icon: 'music' };
const books: Category = { id: 'Book', label: 'books', icon: 'Book' };
const all: Category = { id: 'all', label: 'common.all', icon: 'all' };

export const sorts: [value: string, label: string][] = [
  ['plays', 'media.sortPopularity'],
  ['watchTime', 'media.sortWatchTime'],
  ['quality', 'media.sortWithoutConversion'],
  ['title', 'title'],
  ['added', 'added'],
  ['recent', 'played'],
  ['runtime', 'duration'],
  ['resolution', 'media.sortImageQuality'],
];
export const extraTypes = ['Book', 'AudioBook', 'Episode', 'Audio', 'Season'];
export const removableFilters = ['genre', 'resolution', 'library', 'artist'];

/** Types behind each category. Recent additions group episodes and tracks under their category. */
const catalogueTypes: Record<string, string[]> = { Movie: ['Movie'], Series: ['Series'], MusicAlbum: ['MusicAlbum'] };
const recentTypes: Record<string, string[]> = {
  Movie: ['Movie'],
  Series: ['Series', 'Season', 'Episode'],
  MusicAlbum: ['MusicAlbum', 'Audio', 'Track', 'MusicTrack'],
  Book: ['Book', 'AudioBook'],
};

export function readCategories(params: URLSearchParams, recent: boolean) {
  const types = recent ? recentTypes : catalogueTypes;
  const categories = recent ? [all, movies, series, music, books] : [all, movies, series, music];
  const names = Object.keys(types);
  const type = params.get('type');
  const excluded = (params.get('excludeTypes') || '').split(',').filter(Boolean);
  const excludedNames = names.filter(name => types[name]!.every(value => excluded.includes(value)));
  const selected = type
    ? names.find(name => types[name]!.includes(type) || (name === 'MusicAlbum' && type === 'music') || (name === 'Book' && type.toLowerCase() === 'book'))
    : undefined;
  /** Other content than films, series and albums is on the page. */
  const extras = params.get('types') === 'all' || Boolean(type);

  function isActive(id: string) {
    if (id === 'all') return !excluded.length && !(recent ? type : extras);
    if (!recent) return !extras && excluded.length > 0 && !excluded.includes(id);
    return selected ? selected === id : excludedNames.length > 0 && !excludedNames.includes(id);
  }

  /** Value of `excludeTypes` after a click. The first click keeps one category, the next ones add or remove. */
  function toggle(id: string) {
    const current = recent ? excludedNames : excluded;
    let next: string[];
    if (id === 'all') next = [];
    else if (!current.length || selected) next = names.filter(name => name !== id);
    else if (current.includes(id)) next = current.filter(name => name !== id);
    else next = [...current, id];
    if (next.length >= names.length) next = [];
    return (recent ? next.flatMap(name => types[name]!) : next).join(',');
  }

  return { categories, extras, isActive, toggle };
}

/** Query of `/api/media` for this page. */
export function catalogueQuery(params: URLSearchParams, recent: boolean, extras: boolean) {
  const query = new URLSearchParams(params);
  query.set('limit', recent ? '40' : '50');
  if (recent) {
    query.set('groupSeries', 'true');
    query.set('groupAlbums', 'true');
  }
  query.set('parents', recent || extras ? 'false' : 'true');
  query.set('sortBy', recent ? 'added' : readSort(params));
  return query;
}

export function readSort(params: URLSearchParams) {
  const sort = params.get('sortBy') || params.get('sort') || 'plays';
  // Two names of the same order for the server; only one is in the list.
  return sort === 'duration' ? 'watchTime' : sort;
}
