// State of the history page: address, filters, columns, and the playbacks on screen.
import type { App } from '../../runtime/app';
import {
  COLUMN_KEYS, columnLabelKey, columnsState, moveColumn, restoreColumns, restoreWidths, storeColumns,
  type ColumnKey, type ColumnWidths,
} from '../playback/columns';
import { downloadText } from '../../runtime/download';
import { positive } from '../playback/timeline';
import type { PlaybackItem } from '../playback/types';
import { releaseFocus } from '../../runtime/focus';
import { partyBanners } from './parties';

export const PAGE_SIZE = 50;
export const MINIMUM_WIDTH = 60;
export const DEFAULT_COLUMNS: readonly ColumnKey[] = ['date', 'user', 'media', 'client', 'resolution', 'audioBitrate', 'status', 'duration'];
export const TEXT_FILTERS = ['query', 'client', 'audio', 'subtitle', 'dateFrom', 'dateTo', 'sort', 'playMethod', 'resolution', 'hour'] as const;

export type ExportFormat = 'csv' | 'json';
export type ChipGroup = 'type' | 'servers';
export interface HotAddress { ipAddress: string; attempts?: number }
export interface Alerts { newCountries: number; addresses: HotAddress[] }
export interface Pagination { current: number; pages: number }
export interface HistoryView { items: PlaybackItem[]; columns: ColumnKey[]; banners: Map<number, string> }
export interface JellyfinServer { id: string; name: string }
interface HistoryResponse { items?: PlaybackItem[]; total?: number; newCountryAlerts?: number; topHotIps?: HotAddress[] }

export class HistoryModel {
  readonly params = new URLSearchParams(location.search);
  readonly labels: Record<ColumnKey, string>;
  readonly multiServer: boolean;

  /** Parameters shown by the filter buttons: they follow only the filters really applied. */
  applied = $state.raw(new URLSearchParams());
  columns = $state.raw<ColumnKey[]>([]);
  widths = $state<ColumnWidths>({} as ColumnWidths);
  servers = $state.raw<JellyfinServer[]>([]);
  view = $state.raw<HistoryView | null>(null);
  pagination = $state.raw<Pagination | null>(null);
  alerts = $state.raw<Alerts | null>(null);
  summary = $state('');
  status = $state.raw<{ message: string; failed?: boolean }>({ message: '' });
  loading = $state(true);
  filtered = $state(false);
  exportLocked = $state<Record<ExportFormat, boolean>>({ csv: false, json: false });

  /** Settled once the list asked last is on screen, or has failed. */
  loaded: Promise<void> = Promise.resolve();

  private readonly signal: AbortSignal;
  private offset: number;
  private items: PlaybackItem[] = [];
  private total = 0;
  private sequence = 0;

  constructor(private readonly app: App) {
    const { params } = this;
    this.signal = app.State.pageController.signal;
    this.multiServer = Boolean(app.State.navigation?.multiServer);
    if (params.has('q') && !params.has('query')) params.set('query', params.get('q')!);
    this.offset = Math.max(0, Number(params.get('offset')) || ((Number(params.get('page')) || 1) - 1) * PAGE_SIZE);
    this.columns = restoreColumns(params, DEFAULT_COLUMNS);
    this.widths = restoreWidths(params, MINIMUM_WIDTH, true);
    this.labels = Object.fromEntries(COLUMN_KEYS.map(key => [key, this.t(columnLabelKey(key))])) as Record<ColumnKey, string>;
    this.syncApplied();
  }

  t = (key: string): string => String(this.app.I18n.t(key));

  start() {
    const { user } = this.app.State;
    if (user && (user.isAdmin || String(user.role).toLowerCase() === 'admin')) void this.loadServers();
    this.params.delete('tab');
    void this.load();
  }

  async load(): Promise<void> {
    const { params } = this;
    this.filtered = ['query', 'type', 'client', 'audio', 'subtitle', 'dateFrom', 'dateTo', 'playMethod', 'resolution', 'hour'].some(key => params.get(key))
      || params.get('hideZapped') === 'false'
      || (params.get('sort') || 'date_desc') !== 'date_desc';
    const request = ++this.sequence;
    const current = () => !this.signal.aborted && request === this.sequence;
    this.loading = true;
    this.status = { message: this.t('common.loading') };
    this.pagination = null;
    this.exportLocked = { csv: true, json: true };
    try {
      const data = await this.get<HistoryResponse>(this.queryURL());
      if (!current()) return;
      this.items = Array.isArray(data.items) ? data.items : [];
      this.total = positive(data.total);
      if (this.offset >= this.total && this.offset > 0) {
        this.offset = Math.max(0, (Math.ceil(this.total / PAGE_SIZE) - 1) * PAGE_SIZE);
        this.writeURL();
        return this.load();
      }
      this.summary = this.total ? ` — ${this.app.I18n.tn('count.plays', this.total)}` : '';
      this.showRows();
      this.status = { message: '' };
      releaseFocus('#history-smart-alerts');
      this.alerts = { newCountries: positive(data.newCountryAlerts), addresses: data.topHotIps || [] };
      this.exportLocked = { csv: !this.total, json: !this.total };
    } catch (error) {
      if (current()) this.status = { message: (error as Error).message, failed: true };
    } finally {
      if (current()) this.loading = false;
    }
  }

  goToPage(page: number) {
    this.offset = (page - 1) * PAGE_SIZE;
    this.writeURL();
    void this.load();
  }

  /** Applies the values of the filter form and starts again from the first page. */
  applyForm(values: FormData) {
    for (const key of TEXT_FILTERS) this.setParam(key, String(values.get(key) || '').trim());
    this.params.set('hideZapped', values.has('hideZapped') ? 'true' : 'false');
    this.restart();
  }

  /** Forgets every filter; only the visible columns are kept. */
  clearFilters() {
    for (const key of [...this.params.keys()]) this.params.delete(key);
    this.params.set('cols', this.columns.join(','));
    this.restart();
  }

  applyPreset(preset: string) {
    this.params.delete('playMethod');
    this.params.delete('resolution');
    this.params.set('hideZapped', preset === 'zapped' ? 'false' : 'true');
    if (preset === 'transcode') this.params.set('playMethod', 'Transcode');
    if (preset === 'directPlay') this.params.set('playMethod', 'DirectPlay');
    if (preset === '4k') this.params.set('resolution', '4K');
  }

  /** Adds or removes one value of a multiple filter; the empty value clears it. */
  toggleValue(group: ChipGroup, value: string) {
    const values = (this.params.get(group) || '').split(',').filter(Boolean);
    const next = !value ? [] : values.includes(value) ? values.filter(other => other !== value) : [...values, value];
    this.setParam(group, next.join(','));
  }

  setColumns(columns: ColumnKey[]) {
    this.columns = columns;
    this.saveColumns();
    this.showRows();
  }

  moveColumn(dragged: ColumnKey, target: ColumnKey) {
    if (dragged !== target) this.setColumns(moveColumn(this.columns, dragged, target));
  }

  saveColumns() {
    const saved = this.columns.map(key => ({ key, width: this.widths[key] }));
    try { storeColumns(saved); } catch { /* Browser storage is optional. */ }
    this.params.set('cols', this.columns.join(','));
    this.params.set('colsState', columnsState(saved));
    this.writeURL();
  }

  async export(format: ExportFormat) {
    this.exportLocked[format] = true;
    try {
      const query = new URLSearchParams(this.params);
      for (const key of ['offset', 'limit', 'page']) query.delete(key);
      query.set('format', format);
      const response = await fetch('/api/logs/export?' + query, { signal: this.signal, credentials: 'same-origin' });
      const content = await response.text();
      if (!response.ok) throw Error(content);
      if (this.signal.aborted) return;
      downloadText('jellytrack_logs_export.' + format, content, format === 'json' ? 'application/json' : 'text/csv;charset=utf-8');
      this.status = { message: this.t('common.exported') };
    } catch (error) {
      if (!this.signal.aborted) this.status = { message: (error as Error).message };
    } finally {
      if (!this.signal.aborted) this.exportLocked[format] = false;
    }
  }

  private async loadServers() {
    try {
      const { servers = [] } = await this.get<{ servers?: JellyfinServer[] }>('/api/settings/jellyfin-servers');
      if (!this.signal.aborted) this.servers = servers;
    } catch (error) {
      if (!this.signal.aborted) this.status = { message: (error as Error).message };
    }
  }

  private async get<T>(url: string): Promise<T> {
    const response = await this.app.API.request(url, { signal: this.signal });
    const data = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
    return data;
  }

  private queryURL() {
    const query = new URLSearchParams(this.params);
    if (!query.has('days')) query.set('days', 'all');
    query.set('limit', String(PAGE_SIZE));
    query.set('offset', String(this.offset));
    return '/api/history?' + query;
  }

  private restart() {
    this.offset = 0;
    this.writeURL();
    this.syncApplied();
    this.loaded = this.load();
  }

  private writeURL() {
    this.params.delete('q');
    this.params.delete('page');
    this.params.set('offset', String(this.offset));
    void window.JellyTrackUI.history('/logs?' + this.params, true);
  }

  private setParam(key: string, value: string) {
    if (value) this.params.set(key, value);
    else this.params.delete(key);
  }

  private syncApplied() {
    this.applied = new URLSearchParams(this.params);
  }

  /** Rebuilds the table: opened details close, as on every new list. */
  private showRows() {
    this.view = { items: this.items, columns: this.columns, banners: partyBanners(this.items, (title, names) => String(this.app.I18n.t('logs.watchedTogether', { title, names }))) };
    this.pagination = { current: Math.floor(this.offset / PAGE_SIZE) + 1, pages: Math.max(1, Math.ceil(this.total / PAGE_SIZE)) };
  }
}
