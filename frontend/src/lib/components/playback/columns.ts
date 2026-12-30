// Columns of the playback tables: order and widths are shared by the history and
// profile pages through the same storage entry.
export const COLUMN_KEYS = [
  'date', 'startedAt', 'endedAt', 'user', 'media', 'client', 'ip', 'country',
  'status', 'resolution', 'audioBitrate', 'codecs', 'duration', 'pauseCount', 'audioChanges', 'subtitleChanges',
] as const;
export type ColumnKey = typeof COLUMN_KEYS[number];
export type ColumnWidths = Record<ColumnKey, number>;

const DEFAULT_WIDTHS: ColumnWidths = {
  date: 130, startedAt: 140, endedAt: 140, user: 115, media: 240, client: 140, ip: 140, country: 120,
  status: 170, resolution: 112, audioBitrate: 125, codecs: 120, duration: 90, pauseCount: 70, audioChanges: 70, subtitleChanges: 70,
};
const MAXIMUM_WIDTH = 1200;
const STORAGE_KEY = 'jellytrack.logs.columns.v1';

const isColumn = (key: unknown): key is ColumnKey => COLUMN_KEYS.includes(key as ColumnKey);

export function clampWidth(width: number, minimum: number): number {
  return Math.max(minimum, Math.min(MAXIMUM_WIDTH, width));
}

/** Translation key of a column heading, for example `logs.colDate`. */
export function columnLabelKey(key: ColumnKey): string {
  return 'logs.col' + key.charAt(0).toUpperCase() + key.slice(1);
}

function readStored(): { key?: unknown; width?: unknown }[] {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) || 'null');
    return Array.isArray(saved) ? saved.filter(column => column && typeof column === 'object') : [];
  } catch {
    return [];
  }
}

/** Visible columns: those of the URL or the defaults, in the order last saved by the user. */
export function restoreColumns(params: URLSearchParams, defaults: readonly ColumnKey[]): ColumnKey[] {
  const requested = [...new Set((params.get('cols') || defaults.join(',')).split(',').filter(isColumn))];
  const columns = requested.length < 2 ? [...defaults] : requested;
  const savedOrder = readStored().map(column => column.key).filter(isColumn).filter(key => columns.includes(key));
  return [...new Set([...savedOrder, ...columns])];
}

/** Stored widths, then those of the URL. An unreadable URL width restores the default when `resetInvalid` is set. */
export function restoreWidths(params: URLSearchParams, minimum: number, resetInvalid: boolean): ColumnWidths {
  const widths = { ...DEFAULT_WIDTHS };
  const read = (key: ColumnKey, width: unknown) => clampWidth(Number(width) || DEFAULT_WIDTHS[key], minimum);
  for (const { key, width } of readStored()) {
    if (isColumn(key)) widths[key] = read(key, width);
  }
  for (const entry of (params.get('colsState') || '').split(',')) {
    const [key, width] = entry.split(':');
    if (isColumn(key) && (resetInvalid || Number.isFinite(Number(width)))) widths[key] = read(key, width);
  }
  return widths;
}

export interface SavedColumn { key: ColumnKey; width: number }

export function storeColumns(columns: SavedColumn[]) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(columns));
}

/** Value of the `colsState` URL parameter. */
export function columnsState(columns: SavedColumn[]): string {
  return columns.map(column => column.key + ':' + column.width).join(',');
}

/** Moves the dragged column to the place held by the target column. */
export function moveColumn(columns: ColumnKey[], dragged: ColumnKey, target: ColumnKey): ColumnKey[] {
  const position = columns.indexOf(target);
  const moved = columns.filter(key => key !== dragged);
  moved.splice(position, 0, dragged);
  return moved;
}

/** Shows or hides a column. Returns undefined when only the two mandatory columns would remain. */
export function toggleColumn(columns: ColumnKey[], key: ColumnKey, visible: boolean): ColumnKey[] | undefined {
  if (visible) return [...columns, key];
  return columns.length <= 2 ? undefined : columns.filter(column => column !== key);
}
