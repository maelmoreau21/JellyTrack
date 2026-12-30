import { downloadText } from '../../runtime/download';
import { number, parseDate } from './context';
import type { CleanupMedia, CleanupResponse } from './types';

export const KINDS = ['ghosts', 'abandoned', 'duplicates'] as const;
export type Kind = typeof KINDS[number];

const SOURCES = { ghosts: 'ghostMedia', abandoned: 'abandonedMedia', duplicates: 'duplicateMedia' } as const;

const EXPORT_COLUMNS: Record<Kind, [label: string, key: keyof CleanupMedia][]> = {
  ghosts: [['Title', 'title'], ['Type', 'type'], ['JellyfinId', 'jellyfinMediaId'], ['Size', 'size'], ['DateAdded', 'dateAdded']],
  abandoned: [['Title', 'title'], ['Type', 'type'], ['JellyfinId', 'jellyfinMediaId'], ['MaxCompletionPct', 'maxCompletion'], ['LastPlayed', 'lastPlayed']],
  duplicates: [['Title', 'title'], ['Type', 'type'], ['JellyfinId', 'jellyfinMediaId'], ['Resolution', 'resolution'], ['Library', 'libraryName'], ['Size', 'size']],
};

const normalized = (value: string | undefined) => String(value || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLocaleLowerCase();

function csvCell(value: unknown): string {
  let text = String(value ?? '');
  // A spreadsheet must not run a title as a formula.
  if (/^[\s]*[=+\-@\t\r]/.test(text)) text = "'" + text;
  return '"' + text.replaceAll('"', '""') + '"';
}

/** Media that could be removed, with the filters of the page. */
export class CleanupView {
  data = $state.raw<CleanupResponse | null>(null);
  error = $state('');
  kind = $state<Kind>()!;
  query = $state('');
  /** Caret of the search field while the page is built again after a keystroke. */
  caret: number | undefined;
  period = $state('all');
  size = $state(25);
  sort = $state('completion');
  types = $state<Record<Kind, string>>({ ghosts: 'all', abandoned: 'all', duplicates: 'all' });
  pages = $state<Record<Kind, number>>({ ghosts: 1, abandoned: 1, duplicates: 1 });
  /** Only the movies of the automatic suggestion. */
  smart = $state(false);
  dismissed = $state(false);

  constructor(kind: Kind = 'ghosts') {
    this.kind = kind;
  }

  get suggestions(): CleanupMedia[] {
    return this.data?.staleMoviesRecommendation?.media || [];
  }

  all(kind: Kind): CleanupMedia[] {
    return this.data?.[SOURCES[kind]] || [];
  }

  /** Rows matching the search and the period, whatever their type. */
  matching(kind: Kind): CleanupMedia[] {
    const query = normalized(this.query);
    const rows = this.all(kind).filter(media => normalized(media.title).includes(query));
    if (kind === 'duplicates' || this.period === 'all') return rows;
    const limit = number(this.period.replace('d', '')) * 86400000;
    return rows.filter(media => {
      const value = kind === 'ghosts' ? media.dateAdded || media.createdAt : media.lastPlayed;
      return value && Date.now() - parseDate(value).getTime() <= limit;
    });
  }

  /** Rows of the table, in order, before pagination. */
  rows(kind: Kind): CleanupMedia[] {
    const type = this.types[kind];
    const rows = this.matching(kind).filter(media => type === 'all' || media.type === type);
    if (kind === 'ghosts' && this.smart) {
      const suggested = new Set(this.suggestions.map(media => media.id));
      return rows.filter(media => suggested.has(media.id));
    }
    if (kind !== 'abandoned') return rows;
    return rows.sort((a, b) => this.sort === 'completion'
      ? number(a.maxCompletion) - number(b.maxCompletion)
      : new Date(b.lastPlayed!).getTime() - new Date(a.lastPlayed!).getTime());
  }

  /** Media the search, the period or the type keep out of the table. */
  hidden(kind: Kind): number {
    return this.all(kind).length - this.rows(kind).length;
  }

  /** Whether a search or a period restricts the table. */
  filtered(kind: Kind): boolean {
    return Boolean(this.query) || (kind !== 'duplicates' && this.period !== 'all');
  }

  showAll(kind: Kind) {
    this.query = '';
    this.period = 'all';
    this.types[kind] = 'all';
    this.smart = false;
    this.firstPages();
  }

  firstPages() {
    this.pages = { ghosts: 1, abandoned: 1, duplicates: 1 };
  }

  reviewSuggestions() {
    this.kind = 'ghosts';
    this.period = 'all';
    this.types.ghosts = 'Movie';
    this.smart = true;
    this.pages.ghosts = 1;
  }

  export(format: 'csv' | 'json') {
    const rows = this.rows(this.kind);
    const name = `jellytrack_${this.kind}_${new Date().toISOString().slice(0, 10)}.${format}`;
    if (format === 'json') {
      downloadText(name, JSON.stringify(rows, null, 2), 'application/json');
      return;
    }
    const columns = EXPORT_COLUMNS[this.kind];
    const lines = [
      columns.map(([label]) => csvCell(label)),
      ...rows.map(row => columns.map(([, key]) => csvCell(key === 'dateAdded' ? row.dateAdded || row.createdAt : row[key]))),
    ];
    downloadText(name, lines.map(cells => cells.join(',')).join('\r\n'), 'text/csv;charset=utf-8');
  }
}
