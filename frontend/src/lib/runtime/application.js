import { loadPageModule } from './modules';
import { createUtils } from './utils.js';
import { Toast, createModal } from './overlays.js';
import { createChartHelper } from './charts.js';
import { renderDashboard } from '../pages/dashboard.js';
import { renderNewsletter } from '../pages/newsletter.js';
import { renderWrapped } from '../pages/wrapped.js';
import { renderSetup } from '../pages/setup.js';
import { renderMaintenance } from '../pages/maintenance.js';
let routeRenderer;
export function renderCurrentRoute(navigation) {
  if (navigation?.type === 'enter' || (navigation?.type === 'goto' && navigation.shallow)) return;
  return routeRenderer?.();
}
// Client application: session, routing and the services shared by the pages.

export function startApplication() {
  'use strict';

  function initialLocale() {
    const supported = ['fr', 'en', 'de', 'es', 'it', 'nl', 'pl', 'pt-BR', 'ru', 'zh'];
    const stored = localStorage.getItem('jt_locale');
    if (supported.includes(stored)) return stored;
    let cookie = '';
    try { cookie = decodeURIComponent(document.cookie.split('; ').find(part => part.startsWith('locale='))?.slice(7) || ''); } catch (_) {}
    if (supported.includes(cookie)) return cookie;
    for (const language of navigator.languages || [navigator.language]) {
      const tag = String(language || '').toLowerCase();
      const matched = supported.find(code => code.toLowerCase() === tag) || supported.find(code => code.toLowerCase().split('-')[0] === tag.split('-')[0]);
      if (matched) return matched;
    }
    return 'en';
  }

  const State = {
    navigation: { multiServer: false, wrappedVisible: false },
    user: null, // { username, role, isAdmin, csrfToken }
    locale: initialLocale(),
    translations: {},
    fallbackTranslations: {},
    activeStreamsCount: 0,
    currentPath: window.location.pathname || '/',
    pageController: null,
    pageCleanups: [],
  };

  const I18n = window.JellyTrackUI.createI18n(State, () => window.JellyTrackNavigation.render(), (path, replace, force) => Router.navigate(path, replace, force));
  const Utils = createUtils({ State, I18n });
  const Modal = createModal(I18n);
  const ChartHelper = createChartHelper(I18n);

  const Theme = window.JellyTrackUI.createTheme(() => Router.renderCurrent());

  const API = window.JellyTrackUI.createAPI(State, () => Auth.updateUserUI(), path => Router.navigate(path));

  const Auth = {
    async checkSession() {
      try {
        const res = await fetch('/api/auth/me');
        if (res.ok) {
          State.user = await res.json();
          State.user.isAdmin = ['admin', 'super_admin'].includes(String(State.user.role).toLowerCase());
          try {
            const context = await fetch('/api/navigation');
            if (context.ok) State.navigation = await context.json();
          } catch {}
          this.updateUserUI();
          return true;
        }
      } catch (e) {}
      State.user = null;
      this.updateUserUI();
      return false;
    },

    updateUserUI() {
      window.JellyTrackNavigation.render();
    },

    async login(username, password, rememberMe = false, serverId = '') {
      const res = await fetch('/api/auth/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ username, password, rememberMe, serverId }),
      });
      const data = await res.json();
      if (!res.ok) {
        throw new Error(data.error || 'Identifiants invalides');
      }
      State.user = data;
      State.user.isAdmin = ['admin', 'super_admin'].includes(String(State.user.role).toLowerCase());
      await this.checkSession();
      return data;
    },

    async logout() {
      try {
        await API.request('/api/auth/logout', { method: 'POST' });
      } catch (e) {}
      State.user = null;
      this.updateUserUI();
      Router.navigate('/login?logout=1');
    },
  };

  const app = {
    State, Utils, I18n, API, Auth, Toast, Modal, ChartHelper, Theme,
    get Router() { return Router; },
  };

  const Router = {
    init() {
      // Global click handler for client routing: <a href="..." data-link>
      document.body.addEventListener('click', (e) => {
        if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        const link = e.target.closest('a[data-link]');
        if (link && link.href && link.target !== '_blank' && !link.hasAttribute('download')) {
          const url = new URL(link.href);
          if (url.origin === window.location.origin) {
            e.preventDefault();
            this.navigate(url.pathname + url.search);
          }
        }
      });

      // Delegate dynamic actions without inline scripts or code evaluation.
      document.body.addEventListener('click', e => {
        const button = e.target.closest('[data-stream-action], [data-canned-message], [data-message-timeout], [data-dismiss], [data-attendance-day]');
        if (!button) return;
        const data = button.dataset;
        if (data.streamAction && State.user?.isAdmin) {
          if (data.streamAction === 'message') window.openSendMessageModal?.(data.sessionId, data.userName, data.mediaTitle, data.serverId);
          if (data.streamAction === 'kill') window.confirmKillStream?.(data.sessionId, data.mediaTitle, data.serverId);
        }
        if (data.cannedMessage !== undefined) {
          const input = document.getElementById('send-msg-text');
          if (input) input.value = data.cannedMessage;
        }
        if (data.messageTimeout) window._setMsgTimeout?.(Number(data.messageTimeout));
        if (data.dismiss) {
          const target = document.getElementById(data.dismiss);
          if (target) target.style.display = 'none';
        }
        if (data.attendanceDay !== undefined) window.openAttendanceDrilldown?.(Number(data.attendanceDay), Number(data.attendanceHour), data.attendanceName, Number(data.attendanceCount));
      });
      document.body.addEventListener('keydown', e => {
        if ((e.key === 'Enter' || e.key === ' ') && e.target.matches('[data-attendance-day]')) {
          e.preventDefault();
          e.target.click();
        }
      });
      document.body.addEventListener('error', e => {
        if (e.target.matches?.('img[data-hide-on-error]')) e.target.style.display = 'none';
      }, true);

      this.renderCurrent();
    },

    async navigate(path, replace = false, force = false) {
      if (!force && window.location.pathname + window.location.search === path) return;
      await window.JellyTrackUI.history(path, replace, false);
    },

    async renderCurrent() {
      window.JellyTrackUI.disposePage();
      State.pageController?.abort();
      window.MediaUI?.destroy({ ChartHelper, Modal });
      State.pageCleanups.splice(0).forEach(cleanup => cleanup());
      Object.keys(ChartHelper.instances).forEach(id => ChartHelper.destroy(id));
      Modal.closeAction();
      State.pageController = new AbortController();
      // Pending pages keep a detached container and cannot replace the next page.
      const oldMain = document.getElementById('app-main');
      if (oldMain) oldMain.replaceWith(oldMain.cloneNode(false));
      const path = window.location.pathname || '/';
      const routeChanged = State.currentPath !== path;
      State.currentPath = path;

      // Parity route aliases & redirects
      if (path === '/settings/analytics') {
        this.navigate('/media/analysis', true);
        return;
      }
      if (path === '/settings' || path === '/settings/go-overview' || path === '/settings/go-network') {
        this.navigate('/settings/jellyfin' + window.location.search, true);
        return;
      }
      if (path === '/wrapped') {
        const uid = State.user?.jellyfinUserId || State.user?.id;
        if (uid) {
          this.navigate('/wrapped/' + uid, true);
          return;
        }
      }

      window.JellyTrackNavigation.updateRoute();
      if (routeChanged) window.JellyTrackNavigation.closeMobile();
      window.JellyTrackNavigation.closeSearch(false);

      // Scroll top
      window.scrollTo(0, 0);
      if (routeChanged) document.querySelector('.main-wrapper').scrollTo(0, 0);

      // Auth protection guard
      if (!State.user && path !== '/login' && path !== '/setup/go') {
        this.navigate('/login?callbackUrl=' + encodeURIComponent(path + window.location.search), true);
        return;
      }

      if (path !== '/login') {
        document.body.classList.remove('is-auth-page');
      }

      if (State.user && !State.user.isAdmin && (path === '/' || path === '/users' || path === '/dashboard' || path === '/logs' || path.startsWith('/admin/') || path.startsWith('/settings') || path === '/media/analysis' || path === '/newsletter')) {
        const uid = State.user.jellyfinUserId || State.user.id;
        if (uid) this.navigate('/users/me', true);
        else document.getElementById('app-main').innerHTML = `<div class="empty-state">${I18n.t('ui.administratorsOnly')}</div>`;
        return;
      }

      const routeSignal = State.pageController.signal;
      if (path !== '/login' && path !== '/setup/go') {
        const module = path === '/accounts' ? 'accounts' : path.startsWith('/users/') ? 'profile' : path === '/users' ? 'users' : path.startsWith('/settings') ? 'settings' : path.startsWith('/admin') ? 'admin' : path.startsWith('/media') || path === '/recent' ? 'media-recovery' : path === '/logs' ? 'history' : path === '/about' ? 'about-recovery' : null;
        try {
          const needsCharts = path === '/' || path === '/dashboard' || path.startsWith('/users/') || path.startsWith('/admin');
          await Promise.all([
            ...(needsCharts ? [loadPageModule('chart.min')] : []),
            ...(module ? [loadPageModule(module)] : []),
          ]);
        } catch (error) { if (!routeSignal.aborted) document.getElementById('app-main').textContent = error.message; return; }
        if (routeSignal.aborted) return;
      }

      const main = document.getElementById('app-main');
      const page = { main, api: API, utils: Utils, i18n: I18n, signal: State.pageController.signal, user: State.user, toast: Toast, navigate: (url, replace = false) => Router.navigate(url, replace), cleanup: fn => State.pageCleanups.push(fn) };
      const icon = name => window.JellyTrackNavigation.icon(name);

      if (path === '/accounts') window.AccountsUI.render(main, { API, State, Utils, I18n, Router });
      else if (path === '/login') window.JellyTrackUI.login(main, { API, Auth, I18n, Theme, State, Toast, Router, icon });
      else if (path === '/setup') this.navigate('/', true);
      else if (path === '/setup/go') renderSetup(app);
      else if (path === '/about') window.JellyTrackAbout.render(main, { i18n: I18n, escape: Utils.escapeHtml, locale: State.locale, version: State.navigation.appVersion });
      else if (path === '/newsletter') renderNewsletter(app);
      else if (path === '/users') window.UsersUI.render(main, { API, State, Utils, I18n, Router, Toast });
      else if (path.startsWith('/users/')) window.ProfileUI.render(main, path.split('/')[2], { API, State, Utils, I18n, Router, Toast, Modal });
      else if (path.startsWith('/wrapped/')) renderWrapped(app, path.split('/')[2]);
      else if (path === '/recent' || path === '/media' || path.startsWith('/media/')) window.MediaUI.render(main, path, { API, State, Utils, I18n, Router, Toast, ChartHelper, Modal });
      else if (path === '/logs') window.JellyTrackHistory.mount({ ...page, navigation: State.navigation });
      else if (path.startsWith('/settings/')) window.JellyTrackSettings.mount(page, path.slice('/settings/'.length));
      else if (path === '/admin/maintenance') renderMaintenance(app);
      else if (path.startsWith('/admin/')) window.JellyTrackAdmin.mount(page, path.slice('/admin/'.length));
      else renderDashboard(app);
    },
  };

  ((start) => {
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
    else void start();
  })(async () => {
    // 1. Initialize Theme
    window.JellyTrackNavigation.init({
      user: () => State.user, context: () => State.navigation, locale: () => State.locale,
      t: (key, params) => I18n.t(key, params), escape: Utils.escapeHtml,
      getJSON: (url, options) => API.getJSON(url, options), postJSON: (url, body) => API.postJSON(url, body),
      navigate: path => Router.navigate(path),
      refreshContext: async () => { State.navigation = await API.getJSON('/api/navigation'); }, changeLocale: locale => I18n.changeLocale(locale),
    });
    Theme.init();
    new MutationObserver(() => window.JellyTrackNavigation.updateTheme()).observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });

    // 2. Initialize i18n
    // Translations and session context are independent network operations.
    await Promise.all([I18n.init(), Auth.checkSession()]);

    // Language dropdown bind
    const langSelect = document.getElementById('select-language');
    if (langSelect) {
      langSelect.value = State.locale;
      langSelect.addEventListener('change', (e) => {
        I18n.changeLocale(e.target.value);
      });
    }

    // Sidebar collapse state & button toggle
    const sidebar = document.getElementById('app-sidebar');
    const collapseBtn = document.getElementById('sidebar-collapse-btn');
    if (sidebar) {
      try {
        if (localStorage.getItem('jellytrack_sidebar_collapsed') === 'true') {
          sidebar.classList.add('collapsed');
        }
      } catch (e) {}

      if (collapseBtn) {
        collapseBtn.addEventListener('click', () => {
          sidebar.classList.toggle('collapsed');
          const isCollapsed = sidebar.classList.contains('collapsed');
          window.JellyTrackNavigation.closeSearch(false);
          window.JellyTrackNavigation.updateRoute();
          try {
            localStorage.setItem('jellytrack_sidebar_collapsed', isCollapsed ? 'true' : 'false');
          } catch (e) {}
        });
      }
    }

    // Mobile menu toggle & backdrop click
    const mobileBtn = document.getElementById('mobile-menu-btn');
    const backdrop = document.getElementById('sidebar-backdrop');
    if (mobileBtn && sidebar) {
      mobileBtn.addEventListener('click', () => {
        if (sidebar.classList.contains('mobile-open')) window.JellyTrackNavigation.closeMobile();
        else window.JellyTrackNavigation.openMobile();
      });
    }
    if (backdrop && sidebar) {
      backdrop.addEventListener('click', () => {
        window.JellyTrackNavigation.closeMobile();
      });
    }

    // Logout button
    const logoutBtn = document.getElementById('btn-logout');
    if (logoutBtn) {
      logoutBtn.addEventListener('click', () => Auth.logout());
    }

    // Quick sync button
    const quickSyncBtn = document.getElementById('btn-quick-sync');
    if (quickSyncBtn) {
      quickSyncBtn.addEventListener('click', async () => {
        const icon = document.getElementById('sync-icon');
        if (icon) icon.style.animation = 'spin 1s linear infinite';
        try {
          await API.postJSON('/api/sync', { recentOnly: true });
          Toast.success(I18n.t('ui.jellyfinSyncStarted'));
          Router.renderCurrent();
        } catch (e) {
          Toast.error(e.message);
        } finally {
          if (icon) icon.style.animation = '';
        }
      });
    }

    // Quick live streams pill click jumps to dashboard
    document.getElementById('topbar-live-streams-pill')?.addEventListener('click', () => {
      Router.navigate('/');
    });

    // 3. Update historical sidebar controls after loading translations.
    window.JellyTrackNavigation.render();

    // 5. Mount Router after translations and the verified session are ready.
    routeRenderer = () => Router.renderCurrent();
    Router.init();
  });
}
