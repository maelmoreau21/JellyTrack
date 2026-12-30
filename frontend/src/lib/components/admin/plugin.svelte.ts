import { number, type Admin } from './context';
import type { PluginResponse, Thresholds } from './types';

const ENDPOINT = '/api/admin/plugin/health';
const STORAGE_KEY = 'plugin-health-thresholds-v2';
const DEFAULTS: Thresholds = { gapWarningSec: 600, gapCriticalSec: 900, jitterWarningSec: 180, jitterCriticalSec: 300 };

function storedThresholds(): Thresholds {
  try {
    return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(STORAGE_KEY) || 'null') };
  } catch {
    return { ...DEFAULTS };
  }
}

/** Diagnostics of the Jellyfin plugin and the commands sent to it. */
export class PluginHealth {
  data = $state.raw<PluginResponse | null>(null);
  loading = $state(false);
  error = $state('');
  action = $state<'' | 'test_connection' | 'force_heartbeat'>('');
  thresholds = $state.raw<Thresholds>(storedThresholds());
  #admin: Admin;

  constructor(admin: Admin) {
    this.#admin = admin;
  }

  async #fetch() {
    this.error = '';
    try {
      this.data = await this.#admin.app.API.getJSON<PluginResponse>(ENDPOINT);
    } catch (error) {
      if ((error as Error).name !== 'AbortError') this.error = (error as Error).message;
    }
  }

  async load() {
    this.loading = true;
    this.error = '';
    this.#admin.redraw();
    await this.#fetch();
    this.loading = false;
    this.#admin.redraw();
  }

  async send(action: 'test_connection' | 'force_heartbeat') {
    const { app, t, redraw } = this.#admin;
    const request: { action: string; apiKey?: string } = { action };
    if (action === 'force_heartbeat') {
      const key = prompt(t('pluginHealth.forceHeartbeat') + ' - API key');
      if (key === null) return;
      if (!key.trim()) {
        app.Toast.error(t('pluginHealth.actionFailed'));
        return;
      }
      request.apiKey = key.trim();
    }
    this.action = action;
    this.error = '';
    redraw();
    try {
      const result = await app.API.postJSON<{ ok?: boolean; status?: number; latencyMs: number; response?: { error?: string } }>(ENDPOINT, request);
      if (!result.ok) throw new Error(result.response?.error || `HTTP ${result.status}`);
      const message = action === 'test_connection' ? 'connectionTestCompleted' : 'manualHeartbeatSent';
      app.Toast.success(t('pluginHealth.' + message, { latency: result.latencyMs }));
      await this.#fetch();
    } catch (error) {
      this.error = (error as Error).message;
      app.Toast.error(this.error);
    } finally {
      this.action = '';
      redraw();
    }
  }

  setThreshold(key: keyof Thresholds, value: unknown) {
    const next = { ...this.thresholds, [key]: Math.max(key.startsWith('gap') ? 1 : 0.1, number(value)) };
    // A critical level always stays above its warning level.
    next.gapCriticalSec = Math.max(number(next.gapCriticalSec), number(next.gapWarningSec) + 1);
    next.jitterCriticalSec = Math.max(number(next.jitterCriticalSec), number(next.jitterWarningSec) + 0.1);
    this.#saveThresholds(next);
  }

  resetThresholds() {
    this.#saveThresholds({ ...(this.data?.thresholdDefaults || DEFAULTS) });
  }

  #saveThresholds(thresholds: Thresholds) {
    this.thresholds = thresholds;
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(thresholds));
    } catch {
      // The thresholds still apply until the page is left.
    }
    this.#admin.redraw();
  }
}
