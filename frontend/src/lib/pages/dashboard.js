// Dashboard: filters, live widgets and overview charts.
import { createPredictions } from './dashboard-predictions.js';
import { createAnalyticsTab } from './dashboard-analytics.js';
import { createNetworkTab } from './dashboard-network.js';

export async function renderDashboard(app) {
  const { State, Utils, I18n, API, Auth, Router, Toast, Modal, ChartHelper } = app;
  document.body.classList.remove('is-auth-page');
  const main = document.getElementById('app-main');

  // Default state
  const pageSignal = State.pageController.signal;
  let hwInterval, healthInterval, streamsInterval, liveEvents, liveScope;
  State.pageCleanups.push(() => {
    clearInterval(hwInterval);
    clearInterval(healthInterval);
    clearInterval(streamsInterval);
    liveEvents?.close();
    delete window.openSendMessageModal;
    delete window.confirmKillStream;
    delete window.openAttendanceDrilldown;
    delete window._setMsgTimeout;
  });
  const initialParams = new URLSearchParams(window.location.search);
  let currentTimeRange = initialParams.get('timeRange') || '7d';
  if (!['1d', '24h', '7d', '30d', '90d', '365d', 'all', 'custom'].includes(currentTimeRange)) currentTimeRange = '7d';
  if (currentTimeRange === '24h') currentTimeRange = '1d';
  let customFrom = initialParams.get('from') || '', customTo = initialParams.get('to') || '';
  const appendDateFilters = params => {
    params.set('timeRange', currentTimeRange);
    if (currentTimeRange === 'custom') {
      params.set('from', customFrom);
      params.set('to', customTo);
    }
  };
  let currentMediaType = initialParams.get('type') || '';
  let currentServerId = initialParams.get('servers') || '';
  if (!initialParams.has('servers')) {
    try { currentServerId = localStorage.getItem('jellytrack:server-scope') || ''; } catch (e) {}
  }
  let excludedTypes = (initialParams.get('excludeTypes') || '').split(',').filter(Boolean);
  const excludedLibraries = initialParams.get('excludeLibs') || '';
  const appendMediaFilters = params => {
    if (currentMediaType) params.set('type', currentMediaType);
    if (excludedTypes.length) params.set('excludeTypes', excludedTypes.join(','));
    if (excludedLibraries) params.set('excludeLibs', excludedLibraries);
  };
  const mediaButtonType = type => type === 'Audio' ? 'MusicAlbum' : type;
  const updateMediaButtons = () => document.querySelectorAll('#dash-media-filter .header-filter-btn').forEach(btn => {
    const type = btn.dataset.type;
    const active = currentMediaType ? type === currentMediaType : type ? !excludedTypes.includes(mediaButtonType(type)) : excludedTypes.length === 0;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-pressed', String(active));
  });
  const updateServerButtons = () => {
    const selected = currentServerId.split(',').filter(Boolean);
    document.querySelectorAll('#dash-server-filter-container .header-filter-btn').forEach(btn => {
      const active = btn.dataset.serverId ? selected.length === 0 || selected.includes(btn.dataset.serverId) : selected.length === 0;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', String(active));
    });
  };
  const historyURL = (extra = '') => {
    const params = new URLSearchParams(extra);
    if (activeTab !== 'overview' && !params.has('hideZapped')) params.set('hideZapped', 'false');
    params.set('days', currentTimeRange === 'all' || currentTimeRange === 'custom' || params.has('dateFrom') ? 'all' : String(parseInt(currentTimeRange, 10) || 7));
    if (currentMediaType && !params.has('type')) params.set('type', currentMediaType);
    if (excludedTypes.length) params.set('excludeTypes', excludedTypes.join(','));
    if (excludedLibraries) params.set('excludeLibs', excludedLibraries);
    if (currentServerId) params.set('servers', currentServerId);
    if (currentTimeRange === 'custom' && !params.has('dateFrom')) {
      params.set('dateFrom', customFrom);
      params.set('dateTo', customTo);
    }
    return '/logs?' + params.toString();
  };
  const heatmapURL = (extra, annual = false) => {
    const params = new URLSearchParams(extra);
    if (!annual) appendDateFilters(params);
    appendMediaFilters(params);
    if (currentServerId) params.set('servers', currentServerId);
    if (annual && selectedHeatmapLib !== '_total') params.set('type', selectedHeatmapLib);
    return '/api/heatmap-detail?' + params.toString();
  };
  const filterParams = () => {
    const params = new URLSearchParams();
    appendDateFilters(params);
    appendMediaFilters(params);
    if (currentServerId) params.set('servers', currentServerId);
    return params;
  };
  const view = { pageSignal, filterParams, heatmapURL, historyURL };
  const loadPredictions = createPredictions(app, view);
  const loadGranularAndDeep = createAnalyticsTab(app, view);
  const loadNetworkTab = createNetworkTab(app, view);
  let isDraggableEditing = false;
  let activeTab = 'overview';
  let liveStreamsData = [];
  let liveBandwidth = 0, liveBandwidthKnown = true;
  let forceCardsView = false;
  let selectedHeatmapYear = new Date().getFullYear();
  let selectedHeatmapLib = '_total';
  let selectedMonthlyYear = new Date().getFullYear();

  // Read saved dashboard order (0..9)
  const DEFAULT_ORDER = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
  let dashboardOrder = [...DEFAULT_ORDER];
  try {
    const savedOrder = JSON.parse(localStorage.getItem('JellyTrack-dashboard-order') || 'null');
    if (Array.isArray(savedOrder) && savedOrder.length === DEFAULT_ORDER.length && new Set(savedOrder).size === DEFAULT_ORDER.length && savedOrder.every(id => DEFAULT_ORDER.includes(id))) {
      dashboardOrder = savedOrder;
    }
  } catch (e) {}

  // Mount the converted structure; charts still own their empty containers.
  const dashboardFrame = window.JellyTrackUI.dashboardFrame(main, {t: I18n.t.bind(I18n), locale: State.locale});

  // Helper: Send message to user live playback
  window.openSendMessageModal = (sessionId, userName, mediaTitle, serverId) => {
    let selectedSec = 10;
    const cannedList = [
      I18n.t('ui.theServerRestartsIn5Minutes'),
      I18n.t('ui.pleaseSwitchToDirectPlayOr'),
      I18n.t('ui.technicalMaintenanceInProgressOnThe'),
      I18n.t('ui.enjoyTheMovie'),
    ];

    Modal.showAction({
      title: I18n.t('ui.sendAMessageToName', { name: userName }),
      bodyHtml: `
        <div style="font-size:0.85rem; color:var(--muted-foreground); margin-bottom:0.75rem;">
          ${I18n.t('ui.thisMessagePopsUpAtOnce', { title: Utils.escapeHtml(mediaTitle) })}
        </div>
        <div style="margin-bottom:0.75rem;">
          <span style="font-size:0.75rem; font-weight:600; color:var(--muted-foreground); display:block; margin-bottom:0.35rem;">${I18n.t('ui.readyMadeMessages')}</span>
          <div class="canned-pills">
            ${cannedList.map(c => `<button type="button" class="canned-btn" data-canned-message="${Utils.escapeHtml(c)}">${c}</button>`).join('')}
          </div>
        </div>
        <div style="margin-bottom:0.75rem;">
          <label style="font-size:0.75rem; font-weight:600; display:block; margin-bottom:0.25rem;">${I18n.t('ui.popUpTitle')}</label>
          <input type="text" id="send-msg-header" class="form-input w-full" value="${I18n.t('ui.messageFromTheAdministrator')}" />
        </div>
        <div style="margin-bottom:0.75rem;">
          <label style="font-size:0.75rem; font-weight:600; display:block; margin-bottom:0.25rem;">${I18n.t('ui.messageText')}</label>
          <textarea id="send-msg-text" class="form-input w-full" rows="3" placeholder="${I18n.t('ui.writeYourMessage')}" style="resize:none;"></textarea>
        </div>
        <div style="display:flex; align-items:center; justify-content:space-between; font-size:0.75rem; color:var(--muted-foreground);">
          <span>${I18n.t('ui.displayTime')}</span>
          <div style="display:flex; gap:0.3rem;">
            <button type="button" class="time-pill-btn" id="btn-sec-5" data-message-timeout="5">5s</button>
            <button type="button" class="time-pill-btn active" id="btn-sec-10" data-message-timeout="10">10s</button>
            <button type="button" class="time-pill-btn" id="btn-sec-30" data-message-timeout="30">30s</button>
          </div>
        </div>
      `,
      confirmText: I18n.t('ui.sendToJellyfin'),
      cancelText: I18n.t('ui.cancel'),
      onConfirm: async () => {
        const header = document.getElementById('send-msg-header')?.value || I18n.t('ui.messageFromTheAdministrator');
        const text = document.getElementById('send-msg-text')?.value?.trim();
        if (!text) {
          Toast.error(I18n.t('ui.pleaseEnterAMessage'));
          return;
        }
        try {
          await API.postJSON('/api/jellyfin/send-message', {
            sessionId,
            serverId,
            header,
            message: text,
            text,
            timeoutMs: selectedSec * 1000,
          });
          Toast.success(I18n.t('ui.messageSentToJellyfin'));
        } catch (e) {
          Toast.error(e.message);
        }
      },
    });

    window._setMsgTimeout = (sec) => {
      selectedSec = sec;
      ['5', '10', '30'].forEach(s => {
        const b = document.getElementById(`btn-sec-${s}`);
        if (b) b.classList.toggle('active', s === String(sec));
      });
    };
  };

  // Helper: Kill stream
  window.confirmKillStream = (sessionId, mediaTitle, serverId) => {
    Modal.showAction({
      title: I18n.t('dashboard.killStream') || 'Arrêter le flux',
      bodyHtml: `<p>${I18n.t('ui.forceThisPlaybackToStop')} <b>${Utils.escapeHtml(mediaTitle || 'Session')}</b> ?</p>`,
      confirmText: I18n.t('ui.stopPlayback'),
      cancelText: I18n.t('ui.cancel'),
      onConfirm: async () => {
        try {
          await API.postJSON('/api/jellyfin/kill-stream', { sessionId, serverId });
          Toast.success(I18n.t('ui.streamStopped'));
          refreshLiveStreams();
        } catch (e) {
          Toast.error(e.message || I18n.t('ui.theStreamCouldNotBeStopped'));
        }
      },
    });
  };

  // The optional filter must not delay the dashboard data.
  const loadServerFilter = async () => {
    if (!State.navigation.multiServer) return;
    try {
      const srvRes = await API.getJSON('/api/settings/jellyfin-servers').catch(() => null);
      if (pageSignal.aborted) return;
      const servers = (srvRes && srvRes.servers) ? srvRes.servers : [];
      if (State.navigation.multiServer && servers.length > 1) {
        const srvContainer = document.getElementById('dash-server-filter-container');
        if (srvContainer) {
          srvContainer.style.display = 'inline-flex';
          srvContainer.innerHTML = `
            <button class="header-filter-btn active" data-server-id="">
              <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/></svg>
              <span>${I18n.t('common.all') || 'Tout'}</span>
            </button>
            ${servers.map(s => {
              const sId = s.id || s.jellyfinServerId || '';
              const sName = s.name || s.url || sId;
              return `
                <button class="header-filter-btn" data-server-id="${sId}">
                  <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/></svg>
                  <span>${Utils.escapeHtml(sName)}</span>
                </button>
              `;
            }).join('')}
          `;
          srvContainer.querySelectorAll('.header-filter-btn').forEach(btn => {
            btn.addEventListener('click', () => {
              const id = btn.dataset.serverId;
              let selected = currentServerId.split(',').filter(Boolean);
              selected = id ? selected.includes(id) ? selected.filter(value => value !== id) : [...selected, id] : [];
              currentServerId = selected.join(',');
              try { if (currentServerId) localStorage.setItem('jellytrack:server-scope', currentServerId); else localStorage.removeItem('jellytrack:server-scope'); } catch (e) {}
              document.cookie = `jellytrack_server_scope=${encodeURIComponent(currentServerId)}; path=/; max-age=${currentServerId ? 31536000 : 0}; samesite=lax`;
              updateServerButtons();
              refreshFilteredDashboard();
              refreshLiveStreams();
            });
          });
          updateServerButtons();
        }
      }
    } catch (e) {}
  };

  // 2. Load System Health Widgets
  const loadSystemHealth = async (snapshot) => {
    try {
      const health = snapshot || await API.getJSON('/api/admin/health');
      if (pageSignal.aborted) return;
      const container = document.getElementById('dash-system-health-container');
      if (container) window.JellyTrackUI.dashboardHealth(container, {health, locale: State.locale, t: I18n.t.bind(I18n), icon: window.JellyTrackNavigation.icon, timeAgo: Utils.timeAgo});
    } catch (e) {}
  };

  // 3. Load Hardware Monitor
  const loadHardware = async (snapshot) => {
    try {
      const hardware = snapshot || await API.getJSON('/api/hardware');
      if (pageSignal.aborted) return;
      const container = document.getElementById('dash-hardware-container');
      if (container && hardware?.cpu) window.JellyTrackUI.dashboardHardware(container, {hardware, locale: State.locale, t: I18n.t.bind(I18n), icon: window.JellyTrackNavigation.icon, timeAgo: Utils.timeAgo});
    } catch (e) {}
  };

  const startLiveEvents = () => {
    liveEvents?.close(); liveScope = currentServerId;
    liveEvents = new EventSource('/api/dashboard/live' + (liveScope ? '?servers=' + encodeURIComponent(liveScope) : ''));
    liveEvents.addEventListener('dashboard', event => {
      if (pageSignal.aborted) return;
      try { const data = JSON.parse(event.data); if (data.streams) refreshLiveStreams(data.streams); if (data.hardware) loadHardware(data.hardware); if (data.health) loadSystemHealth(data.health); } catch (error) { console.error('Invalid dashboard event', error); }
    });
    liveEvents.addEventListener('revoked', () => { liveEvents.close(); Auth.checkSession().then(() => Router.renderCurrent()); });
  };

  // 4. Live Streams Poller & Renderer
  const refreshLiveStreams = async (snapshot) => {
    if (liveEvents && liveScope !== currentServerId) startLiveEvents();
    if (document.hidden) return;
    try {
      const res = snapshot || await API.getJSON(`/api/streams${currentServerId ? `?servers=${encodeURIComponent(currentServerId)}` : ''}`);
      if (pageSignal.aborted) return;
      liveStreamsData = res.streams || [];
      liveBandwidth = res.totalBandwidthMbps || 0;
      liveBandwidthKnown = res.bandwidthKnown !== false;
      State.activeStreamsCount = liveStreamsData.length;
      const activeCount = document.getElementById('dash-active-streams');
      if (activeCount) activeCount.textContent = liveStreamsData.length;

      const topbarBadge = document.getElementById('topbar-live-streams-count');
      if (topbarBadge) topbarBadge.textContent = liveStreamsData.length;

      renderLiveStreamsBlock();
    } catch (e) {}
  };

  const renderLiveStreamsBlock = () => {
    const container = document.getElementById('dash-live-streams-body');
    if (!container) return;

    const countEl = document.getElementById('dash-live-header-info');
    if (countEl) {
      const bwText = (liveStreamsData.length && liveBandwidthKnown && liveBandwidth > 0) ? ` (${liveBandwidth} Mbps)` : '';
      countEl.textContent = `${liveStreamsData.length} ${I18n.t('dashboard.activeStreams') || 'flux actifs'}${bwText}`;
    }

    window.JellyTrackUI.dashboardLive(container, {
      streams: liveStreamsData, liveBandwidth, liveBandwidthKnown, forceCardsView,
      multiServer: Boolean(State.navigation.multiServer), isAdmin: Boolean(State.user?.isAdmin), t: I18n.t.bind(I18n)
    });
  };

  // 5. Main Dashboard Data Loader
  let dashboardData = null;
  let dashboardRequest = 0;

  const loadAllDashboard = async () => {
    try {
      const queryDays = currentTimeRange === 'all' ? 'all' : (parseInt(currentTimeRange, 10) || 7);
      const params = new URLSearchParams();
      params.set('days', String(queryDays));
      appendDateFilters(params);
      appendMediaFilters(params);
      if (currentServerId) params.set('servers', currentServerId);

      const requestNumber = ++dashboardRequest;
      const result = await API.getJSON(`/api/dashboard?${params.toString()}`);
      if (requestNumber !== dashboardRequest) return;
      dashboardData = result;
      if (pageSignal.aborted) return;

      // Update Today Stats Banner
      dashboardFrame.setToday(Utils.formatNumber(dashboardData.todayPlays || 0), String(dashboardData.todayHours ?? 0) + 'h', Utils.formatNumber(dashboardData.todayActiveUsers || 0));

      renderDraggableDashboardBlocks();
      loadPredictions();
    } catch (e) {
      if (!pageSignal.aborted) Toast.error(e.message || "Erreur de chargement du tableau de bord");
    }
  };

  // 6. Render Draggable Dashboard (10 Blocks)
  const renderDraggableDashboardBlocks = () => {
    const container = document.getElementById('dash-draggable-container');
    if (!container || !dashboardData) return;

    let serverComparison=document.getElementById('dash-server-comparison');
    if (State.navigation.multiServer) {
      if (!serverComparison) {serverComparison=document.createElement('section');serverComparison.id='dash-server-comparison';serverComparison.className='card';document.getElementById('dash-server-filter-container')?.parentElement.after(serverComparison);}
      serverComparison.innerHTML=`<h3>${I18n.t('ui.activityByServer')}</h3>${(dashboardData.serverActivity || []).map(row => `<p>${Utils.escapeHtml(row.name)} : ${I18n.t('ui.playsPlaySHoursH', { plays: Number(row.plays), hours: Number(row.hours).toFixed(1) })}</p>`).join('')}`;
    }
    const d = dashboardData;
    const b = d.breakdown || { movieViews: 0, movieHours: 0, seriesViews: 0, seriesHours: 0, musicViews: 0, musicHours: 0, booksViews: 0, booksHours: 0 };

    // Define Block Generators
    const blockGenerators = {
      // Block 0: metrics (5 KPI cards)
      0: () => '',

      // Block 1: breadcrumb (4 Breakdown cards)
      1: () => `
        <div class="stat-grid-4">
          <a href="${historyURL(`type=Movie`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${I18n.t('charts.movies')}</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18M17 3v18M3 7.5h4M3 12h18M3 16.5h4M17 7.5h4M17 16.5h4"/></svg>
            </div>
            <div class="metric-glow-blue" style="font-size:1.6rem; font-weight:800;">${b.movieViews || 0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${I18n.t('common.views')}</span></div>
            <div style="font-size:0.75rem; color:#3b82f6; font-weight:600;">${I18n.t('ui.hourshWatched', { hours: b.movieHours || 0 })}</div>
          </a>

          <a href="${historyURL(`type=Episode`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${I18n.t('charts.series')}</span>
              <svg class="nav-icon text-emerald" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="15" x="2" y="7" rx="2"/><polyline points="17 2 12 7 7 2"/></svg>
            </div>
            <div class="metric-glow-emerald" style="font-size:1.6rem; font-weight:800;">${b.seriesViews || 0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${I18n.t('charts.plays')}</span></div>
            <div style="font-size:0.75rem; color:#10b981; font-weight:600;">${I18n.t('ui.hourshWatched', { hours: b.seriesHours || 0 })}</div>
          </a>

          <a href="${historyURL(`type=Audio`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${I18n.t('charts.music')}</span>
              <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>
            </div>
            <div class="metric-glow-amber" style="font-size:1.6rem; font-weight:800;">${b.musicViews || 0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${I18n.t('dashboard.musicTitles')}</span></div>
            <div style="font-size:0.75rem; color:#f59e0b; font-weight:600;">${I18n.t('ui.hourshListened', { hours: b.musicHours || 0 })}</div>
          </a>

          <a href="${historyURL(`type=AudioBook`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${I18n.t('charts.books')}</span>
              <svg class="nav-icon text-violet" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1-2.5-2.5Z"/><path d="M6 6h10M6 10h10"/></svg>
            </div>
            <div class="metric-glow-violet" style="font-size:1.6rem; font-weight:800;">${b.booksViews || 0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${I18n.t('ui.opened')}</span></div>
            <div style="font-size:0.75rem; color:#a855f7; font-weight:600;">${I18n.t('ui.hourshSpent', { hours: b.booksHours || 0 })}</div>
          </a>
        </div>
      `,

      // Block 2: volumes (Bento Hero: ComposedTrendChart + CategoryPieChart)
      2: () => `
        <div class="bento-volumes-grid">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('ui.viewingVolumeActivity')}</div>
                <div class="card-subtitle">${I18n.t('ui.hoursWatchedOverTimeByMedia')}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:350px;">
              <canvas id="chart-composed-trend"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('dashboard.categoryBreakdown') || 'Répartition par catégorie'}</div>
                <div class="card-subtitle">${I18n.t('ui.totalViewingByCategory')}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:350px;">
              <canvas id="chart-category-pie"></canvas>
            </div>
          </div>
        </div>
      `,

      // Block 3: libraryPlays (LibraryDailyPlaysChart)
      3: () => `
        <div class="chart-card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">${I18n.t('dashboard.libraryPlays') || 'Lectures quotidiennes par bibliothèque'}</div>
              <div class="card-subtitle">${I18n.t('ui.dailySessionsStartedByContentType')}</div>
            </div>
          </div>
          <div class="chart-wrap" style="height:320px;">
            <canvas id="chart-library-plays"></canvas>
          </div>
        </div>
      `,

      // Block 4: heatmap (YearlyHeatmap)
      4: () => `
        <div class="card">
          <div class="card-header">
            <div class="card-title-group" style="display:flex; justify-content:space-between; align-items:center; width:100%; flex-wrap:wrap; gap:0.5rem;">
              <div>
                <div class="card-title">${I18n.t('charts.yearlyActivity') || "📅 Carte thermique d'activité annuelle"}</div>
                <div class="card-subtitle" id="dash-heatmap-summary">${I18n.t('ui.sessionsRecordedOverTheYear')}</div>
              </div>
              <div style="display:flex; align-items:center; gap:0.5rem;">
                <button class="btn btn-secondary btn-sm" id="btn-heatmap-prev-year">◀</button>
                <span class="app-chip font-bold" id="heatmap-current-year" style="min-width:60px; text-align:center;">${selectedHeatmapYear}</span>
                <button class="btn btn-secondary btn-sm" id="btn-heatmap-next-year">▶</button>
              </div>
            </div>
            <div style="display:flex; gap:0.4rem; margin-top:0.6rem; flex-wrap:wrap;" id="dash-heatmap-lib-filters">
              ${['_total', ...(d.yearlyHeatmap?.libraryTypes || [])].map(type => `<button class="time-pill-btn ${selectedHeatmapLib === type ? 'active' : ''}" data-lib="${Utils.escapeHtml(type)}">${Utils.escapeHtml(type === '_total' ? I18n.t('common.all') : I18n.t(`common.${{ Movie: 'movies', Series: 'series', Audio: 'music', Book: 'books' }[type] || type}`) || type)}</button>`).join('')}
            </div>
          </div>
          <div class="yearly-heatmap-wrapper" id="dash-heatmap-grid-container" style="padding:1rem;">
            <div class="skeleton" style="height:140px;"></div>
          </div>
        </div>
      `,

      // Block 5: users-platforms (Top Users + PlatformDistributionChart)
      5: () => `
        <div class="dash-grid-2">
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('dashboard.loyalUsers') || '👥 Utilisateurs les plus fidèles'}</div>
                <div class="card-subtitle">${I18n.t('dashboard.loyalUsersDesc') || 'Classement par heures de visionnage sur la période'}</div>
              </div>
            </div>
            <div class="ranking-list" id="dash-top-users-list">
              ${(d.topUsers || []).length > 0 ? (d.topUsers || []).slice(0, 5).map((u, i) => `
                <a href="/users/${encodeURIComponent(u.id || u.jellyfinUserId || '')}" class="ranking-item">
                  <span class="ranking-badge">#${i + 1}</span>
                  <div class="ranking-name">
                    <span style="font-weight:700;">${Utils.escapeHtml(u.username)}</span>
                  </div>
                  <span class="ranking-value">${u.hours || 0}h</span>
                </a>
              `).join('') : `<div class="text-muted-foreground text-sm" style="padding:1rem;">${I18n.t('ui.noRecordedActivity')}</div>`}
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('dashboard.clientEcosystem') || '📱 Écosystème des clients'}</div>
                <div class="card-subtitle">${I18n.t('dashboard.clientEcosystemDesc') || 'Applications et appareils utilisés pour la lecture'}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-platform-dist"></canvas>
            </div>
          </div>
        </div>
      `,

      // Block 6: live-streams (LiveStreamsPanel)
      6: () => `
        <div class="card" id="dash-live-panel">
          <div class="card-header">
            <div class="card-title-group" style="display:flex; justify-content:space-between; align-items:center; width:100%;">
              <div>
                <div class="card-title" style="display:flex; align-items:center; gap:0.5rem;">
                  ${window.JellyTrackNavigation.icon("activity")}
                  ${I18n.t('dashboard.liveStreams') || 'Flux en direct'}
                </div>
                <div class="card-subtitle" id="dash-live-header-info">${I18n.t('ui.liveViewOfCurrentPlayback')}</div>
              </div>
            </div>
          </div>
          <div id="dash-live-streams-body">
            <div class="empty-state text-muted-foreground" style="padding:1.5rem;">${I18n.t('ui.loadingStreams')}</div>
          </div>
        </div>
      `,

      // Block 7: hourly (ActivityByHourChart + DayOfWeekChart)
      7: () => `
        <div class="dash-grid-2">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🕒 ${I18n.t('ui.peakHours')}</div>
                <div class="card-subtitle">${I18n.t('ui.sessionsAcrossThe24HoursOf')}</div>
              </div>
            </div>
            <div id="chart-hourly-active-banner" style="display:none; padding: 0 1.25rem 0.5rem;"></div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-activity-by-hour"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">📅 ${I18n.t('ui.activityByDayOfTheWeek')}</div>
                <div class="card-subtitle">${I18n.t('ui.mondayToSundayComparison')}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-day-of-week"></canvas>
            </div>
          </div>
        </div>
      `,

      // Block 8: new-stats (MonthlyWatchTimeChart + CompletionRatioChart + ClientCategoryChart)
      8: () => `
        <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 320px), 1fr)); gap:1.25rem;">
          <div class="chart-card" style="grid-column:span 1; min-width:0;">
            <div class="card-header">
              <div class="card-title-group" style="display:flex; justify-content:space-between; align-items:center; width:100%;">
                <div>
                  <div class="card-title">📈 ${I18n.t('ui.monthlyViewing')}</div>
                  <div class="card-subtitle">${I18n.t('ui.totalHoursPerMonth')}</div>
                </div>
                <div style="display:flex; align-items:center; gap:0.4rem;">
                  <button class="btn btn-secondary btn-sm" id="btn-monthly-prev-year">◀</button>
                  <span class="app-chip font-bold" id="monthly-current-year">${selectedMonthlyYear}</span>
                  <button class="btn btn-secondary btn-sm" id="btn-monthly-next-year">▶</button>
                </div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-monthly-watch"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🎯 ${I18n.t('dashboard.completionRate')}</div>
                <div class="card-subtitle">${I18n.t('ui.completed90PartialAbandoned15')}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-completion-ratio"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🖥️ ${I18n.t('ui.deviceFamilies')}</div>
                <div class="card-subtitle">${I18n.t('ui.tvWebMobileDesktopOther')}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-client-category"></canvas>
            </div>
          </div>
        </div>
      `,

      // Block 9: server-load (Server Load Timeline)
      9: () => `
        <div class="chart-card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">⚡ ${I18n.t('ui.simultaneousServerLoad')}</div>
              <div class="card-subtitle">${I18n.t('ui.peaksOfSimultaneousStreamsOverTime')}</div>
            </div>
          </div>
          <div class="chart-wrap" style="height:280px;">
            <canvas id="chart-server-load"></canvas>
          </div>
        </div>
      `,
    };

    // Render blocks in current dashboardOrder
    window.JellyTrackUI.disposeDashboardKpis();
    container.innerHTML = dashboardOrder.map((blockId, visualIndex) => `
      <div class="draggable-block-wrapper ${isDraggableEditing ? 'is-editing' : ''}" data-block-id="${blockId}">
        ${isDraggableEditing ? `
          <div class="draggable-block-controls">
            <button class="draggable-move-btn" data-action="up" data-index="${visualIndex}" ${visualIndex === 0 ? 'disabled' : ''} title="Monter">▲</button>
            <button class="draggable-move-btn" data-action="down" data-index="${visualIndex}" ${visualIndex === dashboardOrder.length - 1 ? 'disabled' : ''} title="Descendre">▼</button>
          </div>
        ` : ''}
        ${blockGenerators[blockId] ? blockGenerators[blockId]() : ''}
      </div>
    `).join('');

    const kpiTarget = container.querySelector('[data-block-id="0"]');
    if (kpiTarget) window.JellyTrackUI.dashboardKpis(kpiTarget, {
      data: d, activeStreamsCount: State.activeStreamsCount || 0, currentTimeRange,
      locale: State.locale, t: I18n.t.bind(I18n), icon: window.JellyTrackNavigation.icon,
      formatNumber: Utils.formatNumber, historyURL
    });

    const historicalChartLabels = {
      'chart-composed-trend': 'volumeHistory', 'chart-category-pie': 'categoryBreakdown',
      'chart-library-plays': 'libraryPlays', 'chart-platform-dist': 'clientEcosystem',
      'chart-activity-by-hour': 'hourlyActivity', 'chart-day-of-week': 'dayOfWeekActivity',
      'chart-monthly-watch': 'monthlyTime', 'chart-completion-ratio': 'completionRate',
      'chart-client-category': 'clientFamilies', 'chart-server-load': 'serverLoad',
    };
    Object.entries(historicalChartLabels).forEach(([id, key]) => {
      const card = container.querySelector(`#${id}`)?.closest('.chart-card');
      if (!card) return;
      card.querySelector('.card-title').textContent = I18n.t(`dashboard.${key}`);
      card.querySelector('.card-subtitle').textContent = I18n.t(`dashboard.${key}Desc`);
    });
    container.querySelectorAll('[data-block-id="1"] .breadcrumb-card').forEach((card, index) => {
      const prefix = ['movies', 'series', 'music', 'books'][index];
      const description = ['moviesWatched', 'seriesWatched', 'musicListened', 'booksSpent'][index];
      card.children[0].querySelector('span').textContent = I18n.t(`dashboard.${prefix}Card`);
      card.children[1].querySelector('span').textContent = I18n.t(`dashboard.${['moviesViews', 'seriesPlays', 'musicTitles', 'booksOpened'][index]}`);
      card.children[2].textContent = `${b[`${prefix === 'movies' ? 'movie' : prefix}Hours`] || 0}h ${I18n.t(`dashboard.${description}`)}`;
    });

    // Wire Draggable Move Buttons
    if (isDraggableEditing) {
      container.querySelectorAll('.draggable-move-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          const action = btn.getAttribute('data-action');
          const idx = parseInt(btn.getAttribute('data-index'), 10);
          const targetIdx = action === 'up' ? idx - 1 : idx + 1;
          if (targetIdx >= 0 && targetIdx < dashboardOrder.length) {
            const temp = dashboardOrder[idx];
            dashboardOrder[idx] = dashboardOrder[targetIdx];
            dashboardOrder[targetIdx] = temp;
            localStorage.setItem('JellyTrack-dashboard-order', JSON.stringify(dashboardOrder));
            renderDraggableDashboardBlocks();
          }
        });
      });
    }

    // Render Charts inside the instantiated blocks
    renderChartsForOverview();
    renderLiveStreamsBlock();
    renderHeatmapGrid();
    wireBlockControls();
  };

  // 7. Render Charts inside Overview Blocks
  const renderChartsForOverview = () => {
    if (!dashboardData) return;
    const d = dashboardData;

    // Composed Trend Chart (Volume History)
    const trendEl = document.getElementById('chart-composed-trend');
    if (trendEl) {
      if (d.trendData && d.trendData.length > 0) {
        const labels = d.trendData.map(t => t.time);
        const datasets = [
          { label: I18n.t('charts.movies') + ' (h)', data: d.trendData.map(t => t.movieVolume || 0), color: '#38bdf8' },
          { label: I18n.t('charts.series') + ' (h)', data: d.trendData.map(t => t.seriesVolume || 0), color: '#22c55e' },
          { label: I18n.t('charts.music') + ' (h)', data: d.trendData.map(t => t.musicVolume || 0), color: '#f59e0b' },
          { label: I18n.t('charts.books') + ' (h)', data: d.trendData.map(t => t.booksVolume || 0), color: '#a855f7' },
        ];
        ChartHelper.renderMultiLine('chart-composed-trend', labels, datasets, { isHours: true });
      } else {
        ChartHelper.showEmpty('chart-composed-trend', I18n.t('ui.noTrendAvailable'));
      }
    }

    // Category Pie Chart
    const pieEl = document.getElementById('chart-category-pie');
    if (pieEl) {
      const hasPieData = d.categoryPieData && d.categoryPieData.some(c => (c.value || 0) > 0);
      if (hasPieData) {
        const rawToLocalized = {
          'movies': I18n.t('media.movies') || 'Films',
          'series': I18n.t('media.series') || 'Séries',
          'music': I18n.t('media.music') || 'Musique',
          'books': I18n.t('media.books') || 'Livres',
          'Movie': I18n.t('media.movies') || 'Films',
          'Series': I18n.t('media.series') || 'Séries',
          'Audio': I18n.t('media.music') || 'Musique',
          'Book': I18n.t('media.books') || 'Livres',
        };
        const rawToLogType = {
          'movies': 'Movie',
          'series': 'Episode',
          'music': 'Audio',
          'books': 'AudioBook',
          'Movie': 'Movie',
          'Series': 'Episode',
          'Audio': 'Audio',
          'Book': 'AudioBook',
        };
        const labels = d.categoryPieData.map(c => rawToLocalized[c.name] || c.name);
        const values = d.categoryPieData.map(c => c.value);
        const colors = ['#38bdf8', '#22c55e', '#f59e0b', '#a855f7'];

        ChartHelper.renderDoughnut('chart-category-pie', labels, values, {
          isHours: true,
          colors,
          onClick: (idx) => {
            const item = d.categoryPieData[idx];
            const raw = item ? item.name : '';
            const logType = rawToLogType[raw] || 'Movie';
            Router.navigate(historyURL(`type=${logType}`));
          },
        });
      } else {
        ChartHelper.showEmpty('chart-category-pie', I18n.t('ui.noPlaysInThisPeriod'));
      }
    }

    // Library Daily Plays Chart
    const libEl = document.getElementById('chart-library-plays');
    if (libEl) {
      if (d.trendData && d.trendData.length > 0) {
        const labels = d.trendData.map(t => t.time);
        const datasets = [
          { label: I18n.t('charts.movies'), data: d.trendData.map(t => t.moviePlays || 0), color: '#3b82f6' },
          { label: I18n.t('charts.series'), data: d.trendData.map(t => t.seriesPlays || 0), color: '#22c55e' },
          { label: I18n.t('charts.music'), data: d.trendData.map(t => t.musicPlays || 0), color: '#eab308' },
          { label: I18n.t('charts.books'), data: d.trendData.map(t => t.booksPlays || 0), color: '#a855f7' },
          { label: I18n.t('ui.totalPlays'), data: d.trendData.map(t => t.totalViews || 0), color: '#94a3b8' },
        ];
        ChartHelper.renderMultiLine('chart-library-plays', labels, datasets, { isHours: false });
      } else {
        ChartHelper.showEmpty('chart-library-plays', I18n.t('ui.noRecordedPlays'));
      }
    }

    // Platform Distribution Chart
    const platEl = document.getElementById('chart-platform-dist');
    if (platEl) {
      const hasPlatData = d.platformChartData && d.platformChartData.some(p => (p.value || 0) > 0);
      if (hasPlatData) {
        const labels = d.platformChartData.map(p => p.name);
        const values = d.platformChartData.map(p => p.value);
        ChartHelper.renderDoughnut('chart-platform-dist', labels, values, {
          isHours: false,
          onClick: (idx, label) => Router.navigate(historyURL(`client=${encodeURIComponent(label)}`)),
        });
      } else {
        ChartHelper.showEmpty('chart-platform-dist', I18n.t('ui.noPlatformDetected'));
      }
    }

    // Activity By Hour Chart (0..23h)
    const hourEl = document.getElementById('chart-activity-by-hour');
    if (hourEl) {
      if (d.hourlyChartData && d.hourlyChartData.length > 0) {
        const labels = d.hourlyChartData.map(h => h.hour);
        const values = d.hourlyChartData.map(h => Number(h.count || h.value || 0));
        const maxVal = Math.max(...values, 0);
        const validCounts = values.filter(v => Number.isFinite(v));
        const avg = validCounts.length > 0 ? Math.round(validCounts.reduce((s, v) => s + v, 0) / validCounts.length) : 0;
        const bgColors = values.map(v => v === maxVal && maxVal > 0 ? '#f97316' : '#38bdf8');
        const bannerEl = document.getElementById('chart-hourly-active-banner');

        ChartHelper.renderBar('chart-activity-by-hour', labels, values, {
          backgroundColors: bgColors,
          label: 'Sessions',
          onClick: (idx, label, val) => {
            const count = val !== undefined ? val : values[idx];
            const diff = count - avg;
            const sign = diff >= 0 ? '+' : '';
            const hourNum = label.split(':')[0];
            if (!bannerEl) {
              Router.navigate(historyURL(`hour=${hourNum}`));
              return;
            }
            bannerEl.style.display = 'block';
            bannerEl.innerHTML = `
              <div class="active-hour-banner">
                <div style="display:flex; align-items:center; gap:0.5rem; flex-wrap:wrap;">
                  <span style="font-weight:700; color:#22d3ee;">${label}</span>
                  <span>${count} ${I18n.t('charts.sessions') || 'sessions'}</span>
                  <span style="color:var(--muted-foreground); font-size:0.75rem;">(${sign}${diff} vs moy. ${avg})</span>
                </div>
                <div style="display:flex; align-items:center; gap:0.5rem; margin-left:auto;">
                  <a href="${historyURL(`hour=${hourNum}`)}" data-link class="btn btn-secondary btn-sm" style="padding:0.2rem 0.6rem; font-size:0.75rem; text-decoration:none;">
                    Voir les logs ↗
                  </a>
                  <button type="button" class="btn btn-secondary btn-sm" style="padding:0.15rem 0.45rem; font-size:0.75rem;" data-dismiss="chart-hourly-active-banner">×</button>
                </div>
              </div>
            `;
          },
        });
      } else {
        ChartHelper.showEmpty('chart-activity-by-hour', I18n.t('ui.noHourlyActivity'));
      }
    }

    // Day Of Week Chart (Lun..Dim)
    const dayEl = document.getElementById('chart-day-of-week');
    if (dayEl) {
      // The API names the days in French.
      const [sunday, ...weekdays] = Utils.weekdays();
      const standardDays = ['Lun', 'Mar', 'Mer', 'Jeu', 'Ven', 'Sam', 'Dim'];
      const dayMap = new Map();
      if (d.dayOfWeekChartData && d.dayOfWeekChartData.length > 0) {
        d.dayOfWeekChartData.forEach(item => {
          const raw = (item.day || '').trim();
          const prefix = raw.substring(0, 3);
          dayMap.set(prefix, Number(item.count || 0));
          dayMap.set(raw, Number(item.count || 0));
        });
      }
      const values = standardDays.map(sd => dayMap.get(sd) || 0);
      const maxVal = Math.max(...values, 0);
      const bgColors = values.map(v => v === maxVal && maxVal > 0 ? '#ea580c' : '#059669');
      ChartHelper.renderBar('chart-day-of-week', [...weekdays, sunday], values, {
        backgroundColors: bgColors,
        label: I18n.t('charts.sessions'),
      });
    }

    // Monthly Watch Time Chart
    renderMonthlyWatchChart();

    // Completion Ratio Chart
    const compEl = document.getElementById('chart-completion-ratio');
    if (compEl) {
      const hasCompData = d.completionData && d.completionData.some(c => (c.value || 0) > 0);
      if (hasCompData) {
        const rawToLabel = {
          'completed': I18n.t('dashboard.completed') || 'Terminé',
          'partial': I18n.t('dashboard.partial') || 'Partiel',
          'abandoned': I18n.t('dashboard.abandoned') || 'Abandonné',
        };
        const rawColors = {
          'completed': '#22c55e',
          'partial': '#f59e0b',
          'abandoned': '#ef4444',
        };
        const labels = d.completionData.map(c => rawToLabel[c.name] || c.name);
        const values = d.completionData.map(c => c.value);
        const colors = d.completionData.map(c => rawColors[c.name] || '#94a3b8');
        ChartHelper.renderDoughnut('chart-completion-ratio', labels, values, { colors, isHours: false });
      } else {
        ChartHelper.showEmpty('chart-completion-ratio', I18n.t('ui.noCompletionData'));
      }
    }

    // Client Category Chart (TV, Mobile, Web, Desktop, Autre)
    const clientEl = document.getElementById('chart-client-category');
    if (clientEl) {
      const hasClientData = d.clientCategoryData && d.clientCategoryData.some(c => (c.count || 0) > 0);
      if (hasClientData) {
        const labels = d.clientCategoryData.map(c => c.category === 'Autre' ? I18n.t('ui.other') : c.category);
        const values = d.clientCategoryData.map(c => c.count);
        const catColors = { 'TV': '#6366f1', 'Web': '#3b82f6', 'Mobile': '#22c55e', 'Desktop': '#f59e0b' };
        const bgColors = d.clientCategoryData.map(c => catColors[c.category] || '#71717a');
        ChartHelper.renderHorizontalBar('chart-client-category', labels, values, { backgroundColors: bgColors, label: 'Sessions' });
      } else {
        ChartHelper.showEmpty('chart-client-category', I18n.t('ui.noDeviceType'));
      }
    }

    // Server Load Timeline (Peak Concurrent Streams)
    const loadEl = document.getElementById('chart-server-load');
    if (loadEl) {
      if (d.serverLoadData && d.serverLoadData.length > 0) {
        const labels = d.serverLoadData.map(s => s.time);
        const datasets = [{
          label: I18n.t('ui.maxSimultaneousStreams'),
          data: d.serverLoadData.map(s => s.peakStreams || 0),
          color: '#ec4899',
          fill: true,
        }];
        ChartHelper.renderMultiLine('chart-server-load', labels, datasets, { isHours: false });
      } else {
        ChartHelper.showEmpty('chart-server-load', I18n.t('ui.noSimultaneousPeak'));
      }
    }
  };

  // 8. Render Monthly Watch Chart
  const renderMonthlyWatchChart = () => {
    const monthlyEl = document.getElementById('chart-monthly-watch');
    if (!monthlyEl) return;

    const dataMap = new Map();
    if (dashboardData && dashboardData.monthlyWatchData) {
      dashboardData.monthlyWatchData.forEach(m => dataMap.set(m.month, m.hours));
    }

    const values = [];
    for (let i = 0; i < 12; i++) {
      values.push(dataMap.get(`${selectedMonthlyYear}_${i}`) || 0);
    }
    const maxVal = Math.max(...values, 0);
    const bgColors = values.map(v => v === maxVal && maxVal > 0 ? '#f97316' : '#38bdf8');

    ChartHelper.renderBar('chart-monthly-watch', Utils.months(), values, {
      backgroundColors: bgColors,
      isHours: true,
      onClick: (idx) => {
        const m = String(idx + 1).padStart(2, '0');
        const end = new Date(Date.UTC(selectedMonthlyYear, idx + 1, 0)).toISOString().slice(0, 10);
        Router.navigate(historyURL(`dateFrom=${selectedMonthlyYear}-${m}-01&dateTo=${end}`));
      },
    });
  };

  // 9. Render Yearly Heatmap Grid
  const renderHeatmapGrid = () => {
    const container = document.getElementById('dash-heatmap-grid-container');
    if (!container || !dashboardData || !dashboardData.yearlyHeatmap) return;

    const hm = dashboardData.yearlyHeatmap;
    const dataByType = hm.dataByType || hm.heatmapDataByType || {};
    const entries = dataByType[selectedHeatmapLib] || dataByType['_total'] || [];

    // Build date map
    const dateMap = new Map();
    let totalYearCount = 0;
    entries.forEach(e => {
      dateMap.set(e.date, e.count);
      if (e.date.startsWith(String(selectedHeatmapYear))) {
        totalYearCount += e.count;
      }
    });

    const summaryEl = document.getElementById('dash-heatmap-summary');
    if (summaryEl) summaryEl.textContent = I18n.t('ui.countSessionsRecordedInYear', { count: totalYearCount, year: selectedHeatmapYear });

    // Compute mean and levels
    const counts = Array.from(dateMap.values()).filter(c => c > 0);
    const mean = counts.length > 0 ? counts.reduce((a, b) => a + b, 0) / counts.length : 0;
    const maxCount = counts.length > 0 ? Math.max(...counts) : 0;

    const getLvl = (c) => {
      if (!c || c <= 0) return 0;
      if (mean <= 0) return 1;
      if (c <= mean) return (c / mean < 0.5) ? 1 : 2;
      if (maxCount <= mean) return 3;
      return ((c - mean) / (maxCount - mean) < 0.45) ? 3 : 4;
    };

    // Construct 53 weeks x 7 days calendar
    const jan1 = new Date(Date.UTC(selectedHeatmapYear, 0, 1));
    let curr = new Date(jan1);
    const dayOfWeek = (curr.getUTCDay() + 6) % 7; // Monday = 0
    curr.setUTCDate(curr.getUTCDate() - dayOfWeek); // align to Monday

    const daysInYear = (Date.UTC(selectedHeatmapYear + 1, 0, 1) - Date.UTC(selectedHeatmapYear, 0, 1)) / 86400000;
    const weekCount = Math.ceil((daysInYear + dayOfWeek) / 7);
    // Month labels along the top (53 columns)
    const monthShortNames = Utils.months();
    let lastMonth = -1;
    const weekMonths = [];
    for (let col = 0; col < weekCount; col++) {
      let weekStart = new Date(curr);
      weekStart.setUTCDate(weekStart.getUTCDate() + (col * 7));
      const m = weekStart.getUTCMonth();
      if (weekStart.getUTCFullYear() === selectedHeatmapYear && m !== lastMonth) {
        weekMonths.push({ col, name: monthShortNames[m] });
        lastMonth = m;
      }
    }

    let tableHtml = '<table class="activity-calendar-table"><thead><tr><th style="width:18px;"></th>';
    let curMonthIdx = 0;
    for (let col = 0; col < weekCount; col++) {
      if (curMonthIdx < weekMonths.length && weekMonths[curMonthIdx].col === col) {
        const nextCol = (curMonthIdx + 1 < weekMonths.length) ? weekMonths[curMonthIdx + 1].col : weekCount;
        const span = nextCol - col;
        tableHtml += `<th colspan="${span}" style="font-size:0.65rem; color:var(--muted-foreground); text-align:left; font-weight:600; padding-bottom:3px;">${weekMonths[curMonthIdx].name}</th>`;
        col += span - 1;
        curMonthIdx++;
      } else {
        tableHtml += '<th></th>';
      }
    }
    tableHtml += '</tr></thead><tbody>';

    const [sunday, ...weekdays] = Utils.weekdays('narrow');
    const dayNames = [...weekdays, sunday];

    for (let row = 0; row < 7; row++) {
      tableHtml += '<tr>';
      tableHtml += `<td style="font-size:0.68rem; color:var(--muted-foreground); padding-right:6px; font-weight:600;">${dayNames[row]}</td>`;
      let dayPtr = new Date(curr);
      dayPtr.setUTCDate(dayPtr.getUTCDate() + row);

      for (let col = 0; col < weekCount; col++) {
        const dateStr = dayPtr.toISOString().split('T')[0];
        const isCurYear = dayPtr.getUTCFullYear() === selectedHeatmapYear;
        const count = isCurYear ? (dateMap.get(dateStr) || 0) : 0;
        const lvl = isCurYear ? getLvl(count) : 0;

        tableHtml += `
          <td>
            <div class="activity-calendar-cell cal-lvl-${lvl}" role="button" tabindex="0"
                 title="${dateStr}: ${count} ${I18n.t('charts.sessions')}"
                 data-date="${dateStr}"
                 data-count="${count}"
                 style="${!isCurYear ? 'opacity:0.2;' : ''}">
            </div>
          </td>
        `;
        dayPtr.setUTCDate(dayPtr.getUTCDate() + 7);
      }
      tableHtml += '</tr>';
    }
    tableHtml += '</tbody></table>';

    tableHtml += `
      <div class="heatmap-legend">
        <span>${I18n.t('charts.less') || 'Moins'}</span>
        <span class="activity-calendar-cell cal-lvl-0" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-1" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-2" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-3" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-4" style="display:inline-block;"></span>
        <span>${I18n.t('charts.more') || 'Plus'}</span>
      </div>
    `;

    container.innerHTML = tableHtml;

    // Drill-down modal on cell click
    container.querySelectorAll('.activity-calendar-cell').forEach(cell => {
      cell.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); cell.click(); } });
      cell.addEventListener('click', async () => {
        const date = cell.getAttribute('data-date');
        const count = parseInt(cell.getAttribute('data-count'), 10) || 0;
        if (count === 0) return;

        try {
          const detail = await API.getJSON(heatmapURL(`date=${date}`, true));
          const sessions = detail.sessions || [];

          Modal.showAction({
            title: I18n.t('ui.sessionsOnDateCountPlays', { date, count }),
            bodyHtml: sessions.length > 0 ? `
              <div class="ranking-list" style="max-height:360px; overflow-y:auto;">
                ${sessions.map(s => `
                  <div class="ranking-item">
                    <span class="ranking-badge">▶</span>
                    <div class="ranking-name">
                      <b>${Utils.escapeHtml(s.username)}</b> — ${Utils.escapeHtml(s.mediaTitle)}
                      <div class="text-xs text-muted-foreground">${s.durationMin || 0} min • ${Utils.escapeHtml(s.clientName || 'Client')}</div>
                    </div>
                  </div>
                `).join('')}
              </div>
            ` : `<p class="text-muted-foreground">${I18n.t('ui.noDetailsForThisDate')}</p>`,
            cancelText: I18n.t('ui.close'),
            confirmText: I18n.t('ui.viewFullLogs'),
            onConfirm: () => Router.navigate(historyURL(`dateFrom=${date}&dateTo=${date}`)),
          });
        } catch (err) {}
      });
    });
  };

  // 10. Wire block controls (Year switchers, view toggles)
  const wireBlockControls = () => {
    // Draggable edit toggle
    const btnToggleEdit = document.getElementById('btn-toggle-draggable-edit');
    const editLabel = document.getElementById('draggable-edit-label');
    if (btnToggleEdit) {
      btnToggleEdit.onclick = () => {
        isDraggableEditing = !isDraggableEditing;
        if (editLabel) editLabel.textContent = isDraggableEditing ? (I18n.t('draggable.finishEdit') || 'Terminer') : (I18n.t('draggable.editOrder') || "Modifier l'ordre");
        btnToggleEdit.classList.toggle('btn-primary', isDraggableEditing);
        btnToggleEdit.classList.toggle('btn-secondary', !isDraggableEditing);
        renderDraggableDashboardBlocks();
      };
    }

    // Live view toggle (Gantt vs Cards)
    const btnLiveView = document.getElementById('btn-toggle-live-view');
    if (btnLiveView) {
      btnLiveView.onclick = () => {
        forceCardsView = !forceCardsView;
        renderLiveStreamsBlock();
      };
    }

    // Heatmap Year Switch
    const btnHmPrev = document.getElementById('btn-heatmap-prev-year');
    const btnHmNext = document.getElementById('btn-heatmap-next-year');
    const hmYearEl = document.getElementById('heatmap-current-year');
    if (btnHmPrev) {
      btnHmPrev.onclick = () => {
        selectedHeatmapYear--;
        if (hmYearEl) hmYearEl.textContent = selectedHeatmapYear;
        renderHeatmapGrid();
      };
    }
    if (btnHmNext) {
      btnHmNext.onclick = () => {
        selectedHeatmapYear++;
        if (hmYearEl) hmYearEl.textContent = selectedHeatmapYear;
        renderHeatmapGrid();
      };
    }

    // Heatmap Library filter buttons
    document.querySelectorAll('#dash-heatmap-lib-filters .time-pill-btn').forEach(btn => {
      btn.onclick = () => {
        document.querySelectorAll('#dash-heatmap-lib-filters .time-pill-btn').forEach(b => b.classList.remove('active'));
        btn.classList.add('active');
        selectedHeatmapLib = btn.getAttribute('data-lib') || '_total';
        renderHeatmapGrid();
      };
    });

    // Monthly Watch Year Switch
    const btnMonPrev = document.getElementById('btn-monthly-prev-year');
    const btnMonNext = document.getElementById('btn-monthly-next-year');
    const monYearEl = document.getElementById('monthly-current-year');
    if (btnMonPrev) {
      btnMonPrev.onclick = () => {
        selectedMonthlyYear--;
        if (monYearEl) monYearEl.textContent = selectedMonthlyYear;
        renderMonthlyWatchChart();
      };
    }
    if (btnMonNext) {
      btnMonNext.onclick = () => {
        selectedMonthlyYear++;
        if (monYearEl) monYearEl.textContent = selectedMonthlyYear;
        renderMonthlyWatchChart();
      };
    }
  };

  // 14. Tab switcher click handlers
  document.querySelectorAll('#dashboard-tablist .dash-tab-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      document.querySelectorAll('#dashboard-tablist .dash-tab-btn').forEach(b => b.classList.remove('active'));
      btn.classList.add('active');
      activeTab = btn.getAttribute('data-tab');

      document.getElementById('tab-content-overview')?.classList.toggle('hidden', activeTab !== 'overview');
      document.getElementById('tab-content-analytics')?.classList.toggle('hidden', activeTab !== 'analytics');
      document.getElementById('tab-content-network')?.classList.toggle('hidden', activeTab !== 'network');

      if (activeTab === 'overview') {
        renderChartsForOverview();
      } else if (activeTab === 'analytics') {
        loadGranularAndDeep();
      } else if (activeTab === 'network') {
        loadNetworkTab();
      }
    });
  });

  const refreshFilteredDashboard = async () => {
    document.getElementById('dash-time-select').value = currentTimeRange;
    const params = filterParams();
    await window.JellyTrackUI.history(window.location.pathname + '?' + params.toString(), true);
    loadAllDashboard();
    if (activeTab === 'analytics') loadGranularAndDeep();
    if (activeTab === 'network') loadNetworkTab();
  };
  // 15. Time range pills click handlers
  document.getElementById('dash-time-select').addEventListener('change', event => {
    const range = event.target.value;
    event.target.value = currentTimeRange;
    document.querySelector(`#dash-time-range [data-range="${range}"]`)?.click();
  });
  document.querySelectorAll('#dash-time-range .time-pill-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      if (btn.dataset.range === 'custom') {
        Modal.showAction({
          title: I18n.t('timeRange.custom') || 'Dates personnalisées',
          bodyHtml: `<div class="form-group"><label for="dash-custom-from">${I18n.t('common.from') || 'Du'}</label><input id="dash-custom-from" class="form-input" type="date" value="${Utils.escapeHtml(customFrom)}"></div><div class="form-group"><label for="dash-custom-to">${I18n.t('common.to') || 'Au'}</label><input id="dash-custom-to" class="form-input" type="date" value="${Utils.escapeHtml(customTo)}"></div>`,
          confirmText: I18n.t('common.apply') || 'Appliquer',
          onConfirm: () => {
            const from = document.getElementById('dash-custom-from').value;
            const to = document.getElementById('dash-custom-to').value;
            if (!from || !to || from > to) {
              Toast.error(I18n.t('ui.chooseAStartDateAndA'));
              return false;
            }
            customFrom = from;
            customTo = to;
            currentTimeRange = 'custom';
            document.querySelectorAll('#dash-time-range .time-pill-btn').forEach(b => b.classList.toggle('active', b === btn));
            refreshFilteredDashboard();
          },
        });
        return;
      }
      document.querySelectorAll('#dash-time-range .time-pill-btn').forEach(b => b.classList.remove('active'));
      btn.classList.add('active');
      currentTimeRange = btn.getAttribute('data-range') || '7d';
      refreshFilteredDashboard();
    });
  });

  // 16. Media filter buttons click handlers
  document.querySelectorAll('#dash-media-filter .header-filter-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      const type = mediaButtonType(btn.dataset.type);
      const types = ['Movie', 'Series', 'MusicAlbum', 'Book'];
      if (!type) excludedTypes = [];
      else if (currentMediaType || excludedTypes.length === 0) excludedTypes = types.filter(value => value !== type);
      else excludedTypes = excludedTypes.includes(type) ? excludedTypes.filter(value => value !== type) : [...excludedTypes, type];
      if (excludedTypes.length >= types.length) excludedTypes = [];
      currentMediaType = '';
      updateMediaButtons();
      refreshFilteredDashboard();
    });
  });

  // 17. Refresh button click handler
  const btnRefresh = document.getElementById('btn-refresh-dashboard');
  if (btnRefresh) {
    btnRefresh.addEventListener('click', () => {
      loadSystemHealth();
      loadHardware();
      refreshLiveStreams();
      refreshFilteredDashboard();
      Toast.info(I18n.t('ui.dataRefreshed'));
    });
  }

  document.querySelectorAll('#dash-time-range .time-pill-btn').forEach(btn => btn.classList.toggle('active', btn.dataset.range === currentTimeRange));
  document.getElementById('dash-time-select').value = currentTimeRange;
  updateMediaButtons();
  updateServerButtons();
  // Initial loaders
  await Promise.all([
    loadServerFilter(),
    loadSystemHealth(),
    loadHardware(),
    refreshLiveStreams(),
    loadAllDashboard(),
  ]);

  if (pageSignal.aborted) return;
  startLiveEvents();
}
