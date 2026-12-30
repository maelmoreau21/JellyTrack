// What the dashboard shows: filters, tab and selected years, and the addresses built from them.

export type Tab = 'overview' | 'analytics' | 'network';

export const TOTAL_LIBRARY = '_total';

const RANGES = ['1d', '7d', '30d', '90d', '365d', 'all', 'custom'];
const MEDIA_TYPES = ['Movie', 'Series', 'MusicAlbum', 'Book'];
const SERVER_SCOPE = 'jellytrack:server-scope';
const ONE_YEAR_SECONDS = 31536000;

// The "Music" button carries the type of the tracks, the filter the type of the albums.
const filteredType = (type: string) => type === 'Audio' ? 'MusicAlbum' : type;

const list = (value: string | null) => (value || '').split(',').filter(Boolean);

function storedServers(): string {
  try {
    return localStorage.getItem(SERVER_SCOPE) || '';
  } catch {
    return '';
  }
}

export class DashboardView {
  range = $state('7d');
  from = $state('');
  to = $state('');
  mediaType = $state('');
  excludedTypes = $state.raw<string[]>([]);
  servers = $state('');
  tab = $state<Tab>('overview');
  heatmapYear = $state(new Date().getFullYear());
  heatmapLibrary = $state(TOTAL_LIBRARY);
  monthlyYear = $state(new Date().getFullYear());
  /** Raised to draw the overview charts again when their tab comes back. */
  redraws = $state(0);
  readonly #excludedLibraries: string;

  constructor(search: string) {
    const params = new URLSearchParams(search);
    const range = params.get('timeRange') === '24h' ? '1d' : params.get('timeRange') || '';
    this.range = RANGES.includes(range) ? range : '7d';
    this.from = params.get('from') || '';
    this.to = params.get('to') || '';
    this.mediaType = params.get('type') || '';
    this.servers = params.has('servers') ? params.get('servers') || '' : storedServers();
    this.excludedTypes = list(params.get('excludeTypes'));
    this.#excludedLibraries = params.get('excludeLibs') || '';
  }

  isMediaActive(type: string): boolean {
    if (this.mediaType) return type === this.mediaType;
    if (!type) return this.excludedTypes.length === 0;
    return this.excludedTypes.length > 0 && !this.excludedTypes.includes(filteredType(type));
  }

  toggleMedia(button: string): void {
    const type = filteredType(button);
    let excluded: string[];
    if (!type) excluded = [];
    else if (this.mediaType || this.excludedTypes.length === 0) excluded = MEDIA_TYPES.filter(value => value !== type);
    else if (this.excludedTypes.includes(type)) excluded = this.excludedTypes.filter(value => value !== type);
    else excluded = [...this.excludedTypes, type];
    this.excludedTypes = excluded.length >= MEDIA_TYPES.length ? [] : excluded;
    this.mediaType = '';
  }

  isServerActive(id: string): boolean {
    const selected = list(this.servers);
    return id ? selected.includes(id) : selected.length === 0;
  }

  /** The choice also applies to the other pages, through the storage and a cookie. */
  toggleServer(id: string): void {
    const selected = list(this.servers);
    if (!id) this.servers = '';
    else this.servers = (selected.includes(id) ? selected.filter(value => value !== id) : [...selected, id]).join(',');
    try {
      if (this.servers) localStorage.setItem(SERVER_SCOPE, this.servers);
      else localStorage.removeItem(SERVER_SCOPE);
    } catch { /* The cookie still carries the choice. */ }
    document.cookie = `jellytrack_server_scope=${encodeURIComponent(this.servers)}; path=/; max-age=${this.servers ? ONE_YEAR_SECONDS : 0}; samesite=lax`;
  }

  #setDates(params: URLSearchParams): void {
    params.set('timeRange', this.range);
    if (this.range !== 'custom') return;
    params.set('from', this.from);
    params.set('to', this.to);
  }

  #setExclusions(params: URLSearchParams): void {
    if (this.excludedTypes.length) params.set('excludeTypes', this.excludedTypes.join(','));
    if (this.#excludedLibraries) params.set('excludeLibs', this.#excludedLibraries);
  }

  #setScope(params: URLSearchParams): void {
    if (this.mediaType) params.set('type', this.mediaType);
    this.#setExclusions(params);
    if (this.servers) params.set('servers', this.servers);
  }

  /** Filters as the API and the page address carry them, after the given parameters. */
  filterParams(extra: Record<string, string> = {}): URLSearchParams {
    const params = new URLSearchParams(extra);
    this.#setDates(params);
    this.#setScope(params);
    return params;
  }

  dashboardURL(): string {
    const days = this.range === 'all' ? 'all' : String(parseInt(this.range, 10) || 7);
    return `/api/dashboard?${this.filterParams({ days })}`;
  }

  /** Plays of one hour of the week, within the filters. */
  attendanceURL(day: number, hour: number): string {
    return `/api/heatmap-detail?${this.filterParams({ day: String(day), hour: String(hour) })}`;
  }

  /** Plays of one day of the yearly calendar, which ignores the period. */
  calendarURL(date: string): string {
    const params = new URLSearchParams({ date });
    this.#setScope(params);
    if (this.heatmapLibrary !== TOTAL_LIBRARY) params.set('type', this.heatmapLibrary);
    return `/api/heatmap-detail?${params}`;
  }

  /** Playback history restricted to the filters and to `extra`. */
  historyURL(extra: Record<string, string> = {}): string {
    const params = new URLSearchParams(extra);
    const allDays = this.range === 'all' || this.range === 'custom' || params.has('dateFrom');
    if (this.tab !== 'overview' && !params.has('hideZapped')) params.set('hideZapped', 'false');
    params.set('days', allDays ? 'all' : String(parseInt(this.range, 10) || 7));
    if (this.mediaType && !params.has('type')) params.set('type', this.mediaType);
    this.#setExclusions(params);
    if (this.servers) params.set('servers', this.servers);
    if (this.range === 'custom' && !params.has('dateFrom')) {
      params.set('dateFrom', this.from);
      params.set('dateTo', this.to);
    }
    return `/logs?${params}`;
  }
}
