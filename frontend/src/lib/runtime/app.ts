import type { Component } from 'svelte';
import type { createUtils } from './utils.js';
import type { createModal, Toast } from './overlays.svelte';
import type { createChartHelper } from './charts.js';
import type { createTheme } from './theme';
import type { createI18n, TranslationDictionary } from './i18n';
import type { createAPI } from './api';

export interface SessionUser {
  id?: string;
  username?: string;
  role?: string;
  isAdmin?: boolean;
  jellyfinUserId?: string;
  csrfToken?: string;
}

export interface AppState {
  navigation: {
    multiServer?: boolean;
    wrappedVisible?: boolean;
    newsletterVisible?: boolean;
    newsletterPost?: boolean;
    appVersion?: string;
  };
  user: SessionUser | null;
  locale: string;
  translations: TranslationDictionary;
  fallbackTranslations: TranslationDictionary;
  activeStreamsCount: number;
  currentPath: string;
  pageController: AbortController;
  pageCleanups: (() => void)[];
}

/** Services shared by the pages. Every page component receives them as its `app` property. */
export interface App {
  State: AppState;
  Utils: ReturnType<typeof createUtils>;
  I18n: ReturnType<typeof createI18n>;
  API: ReturnType<typeof createAPI>;
  Auth: { checkSession(): Promise<boolean>; logout(): Promise<void> };
  Toast: typeof Toast;
  Modal: ReturnType<typeof createModal>;
  ChartHelper: ReturnType<typeof createChartHelper>;
  Theme: ReturnType<typeof createTheme>;
  Router: {
    navigate(path: string, replace?: boolean, force?: boolean): Promise<void>;
    renderCurrent(): Promise<void>;
  };
}

/** Icon from the navigation set, as constant SVG markup for `{@html}`. */
export function icon(name: string): string {
  return (window as unknown as { JellyTrackNavigation: { icon(name: string): string } }).JellyTrackNavigation.icon(name);
}

export type PageComponent = Component<any>;
