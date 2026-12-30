import { createContext } from 'svelte';
import type { App } from '../../runtime/app';
import type { LiveFeed } from './live-feed.svelte';
import type { DashboardView } from './view.svelte';

export type Translate = (key: string, params?: Record<string, string | number>) => string;

/** Shared by every part of the dashboard. */
export interface DashboardContext {
  app: App;
  t: Translate;
  view: DashboardView;
  feed: LiveFeed;
}

export const [useDashboard, setDashboard] = createContext<DashboardContext>();
