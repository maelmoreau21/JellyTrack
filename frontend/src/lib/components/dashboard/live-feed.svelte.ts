// Streams in progress and system health: read once, then followed through server-sent events.
import type { App } from '../../runtime/app';
import type { HealthData, StreamsData } from './types';
import type { DashboardView } from './view.svelte';

interface LiveEvent {
  streams?: StreamsData;
  health?: HealthData;
}

export class LiveFeed {
  streams = $state.raw<NonNullable<StreamsData['streams']>>([]);
  bandwidth = $state(0);
  bandwidthKnown = $state(true);
  health = $state.raw<HealthData>();
  /** Last count known by the application, until this page has its own. */
  activeCount = $state(0);
  readonly #app: App;
  readonly #view: DashboardView;
  readonly #signal: AbortSignal;
  #events: EventSource | undefined;
  #scope = '';

  constructor(app: App, view: DashboardView) {
    this.#app = app;
    this.#view = view;
    this.#signal = app.State.pageController.signal;
    this.activeCount = app.State.activeStreamsCount || 0;
  }

  open(): void {
    this.close();
    const { Auth, Router } = this.#app;
    this.#scope = this.#view.servers;
    const events = new EventSource('/api/dashboard/live' + this.#query());
    this.#events = events;
    events.addEventListener('dashboard', event => {
      if (this.#signal.aborted) return;
      try {
        const data = JSON.parse(event.data) as LiveEvent;
        if (data.streams) this.#showStreams(data.streams);
        if (data.health) this.health = data.health;
      } catch (error) {
        console.error('Invalid dashboard event', error);
      }
    });
    events.addEventListener('revoked', () => {
      events.close();
      void Auth.checkSession().then(() => Router.renderCurrent());
    });
  }

  close(): void {
    this.#events?.close();
  }

  async loadHealth(): Promise<void> {
    try {
      const health = await this.#app.API.getJSON<HealthData>('/api/admin/health');
      if (!this.#signal.aborted) this.health = health;
    } catch { /* The bar stays as it was. */ }
  }

  async loadStreams(): Promise<void> {
    this.#followScope();
    if (document.hidden) return;
    try {
      const data = await this.#app.API.getJSON<StreamsData>('/api/streams' + this.#query());
      if (!this.#signal.aborted) this.#setStreams(data);
    } catch { /* The list stays as it was. */ }
  }

  #query(): string {
    return this.#view.servers ? '?servers=' + encodeURIComponent(this.#view.servers) : '';
  }

  /** The events carry the servers chosen when they were opened. */
  #followScope(): void {
    if (this.#events && this.#scope !== this.#view.servers) this.open();
  }

  #showStreams(data: StreamsData): void {
    this.#followScope();
    if (!document.hidden) this.#setStreams(data);
  }

  #setStreams(data: StreamsData): void {
    this.streams = data.streams || [];
    this.bandwidth = data.totalBandwidthMbps || 0;
    this.bandwidthKnown = data.bandwidthKnown !== false;
    this.activeCount = this.streams.length;
    this.#app.State.activeStreamsCount = this.streams.length;
  }
}
