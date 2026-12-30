// State of the history card: address, columns, and the page of playbacks on screen.
import type { App } from '../../runtime/app';
import {
  COLUMN_KEYS, columnLabelKey, columnsState, moveColumn, restoreColumns, restoreWidths, storeColumns,
  type ColumnKey, type ColumnWidths,
} from '../playback/columns';
import { downloadText } from '../../runtime/download';
import type { PlaybackItem } from '../playback/types';
import { releaseFocus } from '../../runtime/focus';
import type { ProfileData, ProfileHistoryPage } from './types';

export const MINIMUM_WIDTH = 48;
export const DEFAULT_COLUMNS: readonly ColumnKey[] = ['date', 'media', 'client', 'resolution', 'audioBitrate', 'status', 'duration'];
const EXPORT_KEYS = [
  'startedAt', 'endedAt', 'title', 'type', 'clientName', 'deviceName', 'resolution', 'bitrate', 'playMethod', 'durationWatched',
  'ipAddress', 'audioLanguage', 'audioCodec', 'subtitleLanguage', 'subtitleCodec',
];

export type ExportFormat = 'csv' | 'json';
export type MenuKind = 'saved' | 'columns';
/** What is on screen until the next redraw: later changes to the address do not show before it. */
export interface HistoryView {
  params: URLSearchParams;
  columns: ColumnKey[];
  items: PlaybackItem[];
  total: number;
  page: number;
  pages: number;
  empty: boolean;
}

function csv(rows: Record<string, unknown>[]): string {
  // A leading apostrophe keeps spreadsheets from running a value as a formula.
  const quote = (value: unknown) => '"' + String(value ?? '').replace(/^[\t\r\n ]*[=+@-]/, match => "'" + match).replace(/"/g, '""') + '"';
  const lines = [EXPORT_KEYS, ...rows.map(row => EXPORT_KEYS.map(key => row[key]))];
  return '\uFEFF' + lines.map(line => line.map(quote).join(',')).join('\r\n');
}

export class ProfileHistoryModel {
  readonly labels: Record<ColumnKey, string>;
  readonly username: string;
  readonly jellyfinId: string;
  readonly serverId: string;

  columns = $state.raw<ColumnKey[]>([]);
  widths = $state<ColumnWidths>({} as ColumnWidths);
  view = $state.raw<HistoryView>({} as HistoryView);
  loading = $state(false);
  exportLocked = $state<Record<ExportFormat, boolean>>({ csv: false, json: false });
  /** Open state of the menu buttons, unknown until each is used in the current view. */
  menuStates = $state<Partial<Record<MenuKind, boolean>>>({});
  menu = $state.raw<{ kind: MenuKind; view: HistoryView } | null>(null);
  session = $state.raw<PlaybackItem | null>(null);
  /** Whether the next view starts with its advanced filters open. */
  advancedOpen = false;

  private readonly signal: AbortSignal;
  private history: ProfileHistoryPage;
  private readonly hasHistory: boolean;
  private sequence = 0;

  constructor(private readonly app: App, private readonly userId: string, readonly params: URLSearchParams, data: ProfileData) {
    this.signal = app.State.pageController.signal;
    this.history = data.history || {};
    this.hasHistory = Boolean(data.charts?.hasHistory);
    this.username = data.username || this.t('common.deletedUser');
    this.jellyfinId = data.jellyfinUserId || userId;
    this.serverId = data.serverId || '';
    this.columns = restoreColumns(params, DEFAULT_COLUMNS);
    this.widths = restoreWidths(params, MINIMUM_WIDTH, false);
    this.labels = Object.fromEntries(COLUMN_KEYS.map(key => [key, this.t(columnLabelKey(key))])) as Record<ColumnKey, string>;
    this.redraw();
  }

  t = (key: string): string => String(this.app.I18n.t(key));

  get formatNumber() { return this.app.Utils.formatNumber; }

  /** Whether the answer was the last one asked for and is now on screen. */
  async load(): Promise<boolean> {
    const request = ++this.sequence;
    const current = () => !this.signal.aborted && request === this.sequence;
    this.lock(true);
    try {
      const data = await this.app.API.getJSON<ProfileData>(this.address(this.params));
      if (!current()) return false;
      this.history = data.history || {};
      this.redraw();
      return true;
    } catch (error) {
      if (!current()) return false;
      this.app.Toast.error((error as Error).message);
      this.lock(false);
      return false;
    }
  }

  /** Changes filters, an empty value removing one, and returns to the first page. */
  applyFilters(updates: Record<string, string>): Promise<boolean> {
    for (const [key, value] of Object.entries(updates)) {
      if (value) this.params.set(key, value);
      else this.params.delete(key);
    }
    this.params.delete('page');
    this.params.delete('historyPage');
    this.writeURL();
    return this.load();
  }

  /** Forgets every parameter except the visible columns. */
  clearFilters() {
    for (const key of [...this.params.keys()]) if (key !== 'cols') this.params.delete(key);
    this.advancedOpen = false;
    this.writeURL();
    void this.load();
  }

  goToPage(page: number) {
    this.params.set('page', String(page));
    this.writeURL();
    void this.load();
  }

  setColumns(columns: ColumnKey[]) {
    this.columns = columns;
    this.saveWidths();
    this.params.set('cols', columns.join(','));
    this.writeURL();
    this.redraw();
  }

  moveColumn(dragged: ColumnKey, target: ColumnKey) {
    this.setColumns(moveColumn(this.columns, dragged, target));
  }

  resized() {
    this.saveWidths();
    this.writeURL();
  }

  openMenu(kind: MenuKind) {
    this.closeMenu();
    this.menu = { kind, view: this.view };
    this.menuStates[kind] = true;
  }

  closeMenu() {
    if (this.menu?.view === this.view) this.menuStates[this.menu.kind] = false;
    this.menu = null;
  }

  async export(format: ExportFormat) {
    const { view } = this;
    this.exportLocked[format] = true;
    try {
      const query = new URLSearchParams(this.params);
      query.set('export', 'true');
      const data = await this.app.API.getJSON<ProfileData>(this.address(query));
      if (this.signal.aborted) return;
      const rows = (data.history?.items || []) as unknown as Record<string, unknown>[];
      const isJSON = format === 'json';
      downloadText('jellytrack-user-history.' + format, isJSON ? JSON.stringify(rows, null, 2) : csv(rows), isJSON ? 'application/json' : 'text/csv;charset=utf-8');
    } catch (error) {
      if (!this.signal.aborted) this.app.Toast.error((error as Error).message);
    } finally {
      if (this.view === view) this.exportLocked[format] = false;
    }
  }

  private address(query: URLSearchParams) {
    return '/api/users/' + encodeURIComponent(this.userId) + '?' + query;
  }

  private writeURL() {
    void window.JellyTrackUI.history(location.pathname + (this.params.size ? '?' + this.params : ''), true);
  }

  private saveWidths() {
    const saved = this.columns.map(key => ({ key, width: this.widths[key] }));
    storeColumns(saved);
    this.params.set('colsState', columnsState(saved));
  }

  private lock(locked: boolean) {
    this.loading = locked;
    this.exportLocked = { csv: locked, json: locked };
  }

  /** Rebuilds the card: fields return to the applied filters and opened details close. */
  private redraw() {
    const items = this.history.items || [];
    this.lock(false);
    this.menuStates = {};
    releaseFocus('#profile-history');
    this.view = {
      params: new URLSearchParams(this.params),
      columns: this.columns,
      items,
      total: Number(this.history.total) || 0,
      page: Number(this.history.page) || 1,
      pages: Number(this.history.totalPages) || 1,
      empty: !this.hasHistory && !items.length && !this.params.size,
    };
  }
}
