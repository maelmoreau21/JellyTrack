import type { App } from '../../runtime/app';

export type Tone = '' | 'ar-green' | 'ar-amber' | 'ar-red' | 'ar-cyan' | 'ar-blue';

/** Services shared by the parts of an administration page. */
export interface Admin extends ReturnType<typeof createFormats> {
  app: App;
  t(key: string, params?: Record<string, string | number>, fallback?: string): string;
  /** Text of a counted thing. */
  tn: App['I18n']['tn'];
  hours: App['Utils']['formatHours'];
  bytes: App['Utils']['formatSize'];
  /** Builds the page again after a change of its state. */
  redraw(): void;
}

export const number = (value: unknown) => Number.isFinite(Number(value)) ? Number(value) : 0;

export function bitrate(value: number | null | undefined): string {
  if (value == null) return '—';
  return number(value) >= 1000 ? (number(value) / 1000).toFixed(1) + ' Mbps' : Math.round(number(value)) + ' kbps';
}

export const seconds = (value: number | null | undefined) => value == null ? 'N/A' : number(value).toFixed(1) + ' s';

/** The server sends SQL dates as well as ISO dates. */
export const parseDate = (value: string) => new Date(value.replace(' ', 'T'));

function createFormats(locale: string, never: string) {
  return {
    locale,
    date: (value: string | null | undefined) => value ? parseDate(value).toLocaleString(locale) : never,
    clock: (value: string) => parseDate(value).toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' }),
    /** Distance in days, such as “3 days ago”. */
    relative(value: string | undefined): string {
      if (!value) return '—';
      const days = (parseDate(value).getTime() - Date.now()) / 86400000;
      return new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(Math.round(days), 'day');
    },
  };
}

export function createAdmin(app: App, redraw: () => void): Admin {
  const t: Admin['t'] = (key, params, fallback) => String(app.I18n.t(key, params, fallback));
  return { app, t, tn: app.I18n.tn, hours: app.Utils.formatHours, bytes: app.Utils.formatSize, redraw, ...createFormats(document.documentElement.lang || 'fr', t('dashboard.never')) };
}
