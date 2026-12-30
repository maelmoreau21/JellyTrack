import type { App } from '../../runtime/app';

export type Translate = (key: string, params?: Record<string, string | number>) => string;
export type Payload = Record<string, unknown>;

/** Settings read by the scheduler and notification pages. The API sends more keys. */
export interface SettingsModel {
  discordAlertsEnabled?: boolean;
  discordWebhookUrl?: string | null;
  discordAlertCondition?: string | null;
  maxConcurrentTranscodes?: number | null;
  newsletterAccess?: string | null;
  schedulerIntervals?: Record<string, number> | null;
  resolutionThresholds?: { schedulerIntervals?: Record<string, number> } | null;
  wrappedVisible?: boolean;
  wrappedPeriodEnabled?: boolean;
  wrappedStartMonth?: number | null;
  wrappedStartDay?: number | null;
  wrappedEndMonth?: number | null;
  wrappedEndDay?: number | null;
}

/** What every settings form receives. */
export interface FormProps {
  model: SettingsModel;
  t: Translate;
  /** Label of the submit button when it is not the usual one. */
  saveLabel?: string;
  submitting: boolean;
  onsave: (payload: Payload, message?: string) => void;
}

export const PLANNINGS = [
  { key: 'recentSyncEveryHours', title: 'recentSync', hint: 'schedulerRecentIntervalHint', min: 1, max: 24, step: 1, fallback: 6 },
  { key: 'fullSyncEveryHours', title: 'fullSync', hint: 'schedulerFullIntervalHint', min: 24, max: 168, step: 24, fallback: 48 },
  { key: 'integrityCheckEveryHours', title: 'integrityCheckTask', hint: 'schedulerIntegrityIntervalHint', min: 1, max: 168, step: 1, fallback: 6 },
  { key: 'backupEveryHours', title: 'backupTask', hint: 'schedulerBackupIntervalHint', min: 1, max: 168, step: 1, fallback: 24 },
] as const;

export const object = (value: unknown): Record<string, any> =>
  value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, any> : {};

export function schedulerIntervals(model: SettingsModel): Record<string, number> {
  return {
    ...Object.fromEntries(PLANNINGS.map(({ key, fallback }) => [key, fallback])),
    ...object(model.resolutionThresholds?.schedulerIntervals),
    ...object(model.schedulerIntervals),
  };
}

/** Value of a number field, empty when the saved value is not a number. */
export const numeric = (value: unknown): number | null => Number.isFinite(Number(value)) ? value as number : null;

/** Whole number within bounds. An empty field counts as zero. */
export const clamp = (value: number | null | undefined, min: number, max: number) =>
  Math.max(min, Math.min(max, Math.round(Number(value))));

/** Whether the saved settings hold every value that was sent. */
export function contains(actual: any, expected: unknown): boolean {
  if (Array.isArray(expected)) {
    return Array.isArray(actual) && JSON.stringify([...actual].sort()) === JSON.stringify([...expected].sort());
  }
  if (expected && typeof expected === 'object') {
    return Object.entries(expected).every(([key, value]) => contains(actual?.[key], value));
  }
  return actual === expected;
}

/** Refuses an HTTP error as well as an answer marked `success: false`. */
export function accepted<T extends { success?: boolean; error?: string; message?: string }>(response: Response, data: T, t: Translate): T {
  if (!response.ok || data.success === false) {
    throw new Error(data.error || data.message || `${t('common.networkError')} (HTTP ${response.status})`);
  }
  return data;
}

export interface TaskResult {
  success?: boolean;
  error?: string;
  message?: string;
  backupURL?: string;
  preview?: { samples?: UnidentifiedMedia[] };
  unresolvedSamples?: UnidentifiedMedia[];
}

export interface UnidentifiedMedia { title: string; reason: string; remoteId: string }

const TASK_TIMEOUT_MS = 31 * 60 * 1000;

/** Starts a server task. The same task cannot be started twice from this page. */
export function createTaskRunner({ API }: App, t: Translate) {
  const running = new Set<string>();
  return async (url: string, payload: Payload): Promise<TaskResult> => {
    if (running.has(url)) throw new Error(t('ui.thisTaskIsAlreadyRunning'));
    running.add(url);
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    // The API client bounds the wait for the headers only, not for the body.
    const timeout = new Promise<never>((_, reject) => {
      timer = setTimeout(() => {
        controller.abort();
        reject(new Error(t('ui.theResponseTimedOutCheckTheLogs')));
      }, TASK_TIMEOUT_MS);
    });
    const request = async () => {
      const response = await API.request(url, { method: 'POST', body: payload, signal: controller.signal });
      return accepted(response, await response.json() as TaskResult, t);
    };
    try {
      return await Promise.race([request(), timeout]);
    } finally {
      clearTimeout(timer);
      running.delete(url);
    }
  };
}
