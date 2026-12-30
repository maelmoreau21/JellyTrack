import { flushSync, mount, unmount } from 'svelte';
import Sidebar from './components/Sidebar.svelte';
import type { SidebarConfig, SidebarController } from './sidebar-types';
import About from './components/About.svelte';
import Login from './components/Login.svelte';
import Backups from './components/Backups.svelte';
import type { SettingsContext } from './settings-types';
import type { BackupContext } from './backup-types';
import Accounts from './components/Accounts.svelte';
import type { AccountContext } from './account-types';
import Users from './components/Users.svelte';
import type { UsersContext } from './users-types';
import type { LoginContext } from './login-types';
import { goto } from '$app/navigation';
import { createTheme } from './runtime/theme';
import { createI18n } from './runtime/i18n';
import { createAPI } from './runtime/api';
import type { PageComponent } from './runtime/app';

export type Translate = (key: string, params?: Record<string, string>) => unknown;
export interface NavigationContext {
  user: { isAdmin?: boolean; jellyfinUserId?: string; role?: string } | null;
  context: { multiServer?: boolean; wrappedVisible?: boolean; newsletterVisible?: boolean };
  t: Translate;
  icon: (name: string) => string;
}
export interface AboutContext {
  i18n: { t: Translate };
  locale: string;
  version?: string;
}

declare global {
  interface Window {
    JellyTrackUI: {
      createTheme: typeof createTheme;
      createI18n: typeof createI18n;
      createAPI: typeof createAPI;
      sidebar: (target: HTMLElement, config: SidebarConfig, icon: (name: string) => string, logo: string) => SidebarController;
      about: (target: HTMLElement, context: AboutContext) => void;
      login: (target: HTMLElement, context: LoginContext) => void;
      backups: (target: HTMLElement, context: BackupContext) => void;
      settings: (target: HTMLElement, context: SettingsContext) => Promise<void>;
      accounts: (target: HTMLElement, context: AccountContext) => void;
      users: (target: HTMLElement, context: UsersContext) => void;
      page: (component: PageComponent, target: HTMLElement, props: Record<string, unknown>) => void;
      disposePage: () => void;
      history: (path: string, replace: boolean, shallow?: boolean) => Promise<void>;
    };
  }
}

export function installViewRenderers() {
  let page: ReturnType<typeof mount> | undefined;
  const disposePage = () => {
    if (page) { void unmount(page); page = undefined; }
  };
  window.JellyTrackUI = {
    createTheme,
    createI18n,
    createAPI,
    history(path, replace, shallow = true) {
      return goto(path, { state: {}, shallow, replace });
    },
    sidebar(target, config, icon, logo) {
      const component = flushSync(() => mount(Sidebar, { target, props: { config, icon, logo } }));
      return {
        render: () => flushSync(() => component.render()),
        updateTheme: () => flushSync(() => component.updateTheme()),
        updateRoute: () => flushSync(() => component.updateRoute()),
        openMobile: () => component.openMobile(),
        closeMobile: () => component.closeMobile(),
        openSearch: () => component.openSearch(),
        closeSearch: clear => component.closeSearch(clear),
        search: () => component.search()
      };
    },
    about(target, context) {
      disposePage();
      page = mount(About, { target, props: context });
    },
    login(target, context) {
      disposePage();
      page = mount(Login, { target, props: { context } });
    },
    backups(target, context) {
      disposePage();
      target.replaceChildren();
      page = flushSync(() => mount(Backups, { target, props: { context } }));
    },
    async settings(target, context) {
      const { default: Settings } = await import('./components/Settings.svelte');
      if (context.signal?.aborted) return;
      disposePage();
      target.replaceChildren();
      page = flushSync(() => mount(Settings, { target, props: { context } }));
    },
    accounts(target, context) {
      disposePage();
      target.replaceChildren();
      page = flushSync(() => mount(Accounts, { target, props: { context } }));
    },
    users(target, context) {
      disposePage();
      target.replaceChildren();
      page = flushSync(() => mount(Users, { target, props: { context } }));
    },
    page(component, target, props) {
      disposePage();
      target.replaceChildren();
      page = flushSync(() => mount(component, { target, props }));
    },
    disposePage
  };
}
