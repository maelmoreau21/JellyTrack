import type { ApiRequestOptions } from './runtime/api';

export interface BackupEntry {
  name: string;
  date: string;
  type?: string;
  sizeMb?: number;
  size?: number;
}
/** Every row of an imported file is in exactly one count. */
export interface HistoryImportReport {
  total: number;
  imported: number;
  duplicates: number;
  unknownUsers: number;
  missingTitles: number;
  excluded: number;
  invalid: number;
  first: string | null;
  last: string | null;
}
export interface BackupContext {
  api: {
    getJSON(url: string): Promise<{ backups?: BackupEntry[]; servers?: { id: string; name: string }[]; imported?: number }>;
    request(url: string, options: ApiRequestOptions): Promise<Response>;
  };
  i18n: { t(key: string, values?: Record<string, unknown>): string; locale?: string };
  utils: { formatSize(bytes: number): string };
  signal?: AbortSignal;
  user: { isAdmin?: boolean } | null;
  navigate(url: string): unknown;
  icon(name: string): string;
}
