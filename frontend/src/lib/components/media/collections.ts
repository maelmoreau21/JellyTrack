// Names, sizes and search of the libraries.
import type { MediaServices } from './services';
import type { Library, TypeCount } from './types';

const typeLabels: Record<string, string> = { Movie: 'movies', Series: 'series', MusicAlbum: 'music', Book: 'books', AudioBook: 'books' };
const libraryLabels: Record<string, string> = {
  movies: 'common.movies',
  tvshows: 'common.series',
  music: 'common.music',
  books: 'books',
  filmsuhd: 'common.filmsuhd',
  seriesuhd: 'common.seriesuhd',
};

export function libraryDuration(s: MediaServices, value: unknown) {
  const duration = Number(value || 0);
  const days = Math.floor(duration / 86400000);
  const { formatUnit } = s.app.Utils;
  const hours = formatUnit(Math.floor(duration % 86400000 / 3600000), 'hour');
  return days ? `${formatUnit(days, 'day')} ${hours}` : hours;
}

export function libraryName(s: MediaServices, library: Library) {
  // The key comes from the library's own name. Its collection type would call
  // every film library "Movies", whatever its owner named it.
  const key = libraryLabels[String(library.key || library.name).toLowerCase()];
  const localized = key ? s.t(key) : '';
  if (localized && !localized.includes('.')) return localized;
  return String(library.name || s.t('unknown'))
    .replace(/[_-]+/g, ' ')
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .replace(/\b\w/g, letter => letter.toUpperCase());
}

/** Name given by the owner, when it says more than the title of the card. */
export function ownerName(library: Library, title: string) {
  // Generic names come from synchronization, not from the library's owner.
  const generic = /^(movies|tv ?shows|music|books|collections)$/i.test(library.name);
  return generic || String(library.name).toLocaleLowerCase() === title.toLocaleLowerCase() ? '' : library.name;
}

export function countLabel(s: MediaServices, row: TypeCount) {
  return `${s.count(row.count)} ${s.lower(s.t(typeLabels[row.type]!))}`;
}

export function libraryContent(s: MediaServices, library: Library) {
  const label = (library.types || []).filter(row => typeLabels[row.type]).map(row => countLabel(s, row)).join(', ');
  return label || `${s.count(library.totalItems)} ${s.t('recent.mediaCount')}`;
}

/** Number of items of each kind over all libraries; audiobooks count as books. */
export function totalContent(libraries: Library[]): TypeCount[] {
  const rows = libraries.flatMap(library => library.types || []);
  return ['Movie', 'Series', 'MusicAlbum', 'Book'].map(type => ({
    type,
    count: sum(rows.filter(row => row.type === type || (type === 'Book' && row.type === 'AudioBook'))),
  })).filter(row => row.count > 0);
}

/** Episodes and tracks, which the main count leaves out. */
export function childContent(library: Library): TypeCount[] {
  return ['Episode', 'Audio', 'Track']
    .map(type => ({ type, count: sum((library.ignoredCounts || []).filter(row => row.type === type)) }))
    .filter(row => row.count);
}

function sum(rows: TypeCount[]) {
  return rows.reduce((total, row) => total + Number(row.count || 0), 0);
}

export function searchLibraries(s: MediaServices, libraries: Library[], search: string) {
  const { locale } = s.app.State;
  const wanted = s.lower(search);
  const text = (library: Library) => [
    `${libraryName(s, library)} ${library.name}`,
    (library.scopes || []).map(scope => `${scope.name} ${scope.server}`).join(' '),
    (library.types || []).map(row => `${row.count} ${s.type(row.type)}`).join(' '),
  ].join(' ');
  return libraries
    .filter(library => s.lower(text(library)).includes(wanted))
    .sort((a, b) => libraryName(s, a).localeCompare(libraryName(s, b), locale));
}
