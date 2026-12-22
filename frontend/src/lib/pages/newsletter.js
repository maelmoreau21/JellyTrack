// Monthly recap, its image and the Discord post.
export async function renderNewsletter(app) {
  const { State, Utils, I18n, API, Modal } = app;
  const main = document.getElementById('app-main');
  const pageSignal = State.pageController.signal;
  const tr = (key, fallback) => I18n.t(`newsletter.${key}`) || fallback;
  const escape = Utils.escapeHtml;
  const mediaType = type => I18n.t({ Movie: 'common.movie', Series: 'common.seriesSingular', Season: 'common.season', Episode: 'common.episode', MusicAlbum: 'common.album', Audio: 'common.track', Track: 'common.track', Book: 'common.book', AudioBook: 'common.audiobook' }[type] || '') || type;
  const icon = name => window.JellyTrackNavigation.icon(name === 'play' ? 'playCircle' : name);
  main.innerHTML = `<div class="newsletter-recovery">${window.JellyTrackNavigation.mediaTabs('')}<div class="newsletter-loading skeleton" style="height:500px"></div></div>`;
  try {
    const data = await API.getJSON('/api/newsletter');
    if (pageSignal.aborted) return;
    const media = data.topMedia || [], users = data.topUsers || [], leader = users[0];
    const totalHours = Math.round(Number(data.totalHours) || 0);
    const date = value => new Date(value).toLocaleDateString(State.locale, { day: '2-digit', month: 'short', year: 'numeric' });
    const dateRange = data.startDate && data.endDate ? `${date(data.startDate)} – ${date(data.endDate)}` : data.dateRange || '';
    const poster = item => {
      const params = new URLSearchParams({ itemId: item.jellyfinMediaId || item.jellyfinId || '', type: 'Primary', maxWidth: '160', fallback: 'none' });
      if (item.serverId) params.set('serverId', item.serverId);
      return item.jellyfinMediaId || item.jellyfinId ? `<img src="/api/jellyfin/image?${escape(params.toString())}" alt="${escape(item.title)}" loading="lazy" data-hide-on-error>` : '';
    };
    main.innerHTML = `
      <div class="newsletter-recovery">
        ${window.JellyTrackNavigation.mediaTabs('')}
        <article class="rewind-card">
          <header class="rewind-hero"><span class="rewind-sparkles" aria-hidden="true">${icon("sparkles")}</span><h1>JellyTrack Rewind</h1><p>${tr('monthlyRecap', I18n.t('newsletter.monthlyRecap'))}</p><time>${escape(dateRange)}</time></header>
          <div class="rewind-content">
            <div class="rewind-metrics">
              <div class="rewind-metric"><span aria-hidden="true">${icon("clock")}</span><strong class="metric-glow-emerald">${Utils.formatNumber(totalHours)}h</strong><p>${tr('hoursWatched', I18n.t('newsletter.hoursWatched'))}</p></div>
              <div class="rewind-metric"><span aria-hidden="true">${icon("play")}</span><strong class="metric-glow-blue">${Utils.formatNumber(data.totalPlays || 0)}</strong><p>${tr('totalPlays', I18n.t('ui.totalPlays'))}</p></div>
            </div>
            <section class="rewind-podium"><h2>${icon("trophy")} ${tr('videoPodium', I18n.t('newsletter.videoPodium'))}</h2>
              ${media.slice(0, 3).map((item, index) => `<div class="rewind-podium-item"><strong class="rewind-rank">${index + 1}</strong><div class="rewind-poster">${poster(item)}</div><div class="rewind-media-title"><h3>${escape(item.title)}</h3><p>${escape(mediaType(item.type))}</p></div><strong class="metric-glow-emerald">${Number(item.hours || 0).toFixed(1)}h</strong></div>`).join('') || `<p class="text-muted-foreground">${I18n.t('common.noData')}</p>`}
            </section>
            ${leader ? `<section class="rewind-viewer"><span class="rewind-viewer-icon" aria-hidden="true">${icon("users")}</span><div><p>${tr('bestViewer', I18n.t('ui.bestViewer'))}</p><h2>${escape(leader.username)}</h2></div><div class="rewind-viewer-hours"><strong class="metric-glow-violet">${Math.round(leader.hours || 0)}h</strong><p>${tr('hoursWatched', I18n.t('newsletter.hoursWatched'))}</p></div></section>` : ''}
          </div>
        </article>
        <div class="rewind-actions"><button class="btn btn-primary" id="btn-download-rewind">${icon("download")} ${I18n.t('ui.downloadInfographicPng')}</button><button class="btn btn-secondary" id="btn-post-discord">${icon("send")} ${I18n.t('ui.postToDiscord')}</button></div>
        <p id="rewind-result" role="status" aria-live="polite"></p>
        ${media.length > 3 || users.length > 1 ? `<details class="rewind-complements"><summary>${I18n.t('ui.additionalRankings')}</summary><div class="dash-grid-2"><section><h3>${I18n.t('ui.moreMediaThisMonth')}</h3>${media.slice(3).map(item => `<div class="newsletter-top-item"><span>${escape(item.title)}</span><span>${Number(item.hours || 0).toFixed(1)}h · ${item.plays || 0} ${I18n.t('dashboard.readings')}</span></div>`).join('') || `<p>${I18n.t('common.noData')}</p>`}</section><section><h3>${I18n.t('ui.moreViewers')}</h3>${users.slice(1).map(user => `<div class="newsletter-top-item"><span>${escape(user.username)}</span><span>${Number(user.hours || 0).toFixed(1)}h</span></div>`).join('') || `<p>${I18n.t('common.noData')}</p>`}</section></div></details>` : ''}
      </div>`;
    const result = (message, error = false) => {
      const element = document.getElementById('rewind-result');
      if (element) { element.textContent = message; element.className = error ? 'text-danger' : 'text-emerald'; }
    };
    document.getElementById('btn-download-rewind').addEventListener('click', () => {
      const button = document.getElementById('btn-download-rewind'); button.disabled = true;
      try {
        const canvas = document.createElement('canvas'); canvas.width = 1080; canvas.height = 1350;
        const context = canvas.getContext('2d');
        if (!context) throw new Error(I18n.t('ui.cannotGenerateTheInfographic'));
        const background = context.createLinearGradient(0, 0, 1080, 1350);
        background.addColorStop(0, '#0f172a'); background.addColorStop(.4, '#1e1b4b'); background.addColorStop(1, '#090d16');
        context.fillStyle = background; context.fillRect(0, 0, 1080, 1350);
        const glow = context.createRadialGradient(540, 200, 10, 540, 200, 450);
        glow.addColorStop(0, 'rgba(170,92,195,.4)'); glow.addColorStop(1, 'transparent'); context.fillStyle = glow; context.fillRect(0, 0, 1080, 600);
        const label = (text, x, y, size, color, align = 'left', bold = false, width) => {
          context.fillStyle = color; context.font = `${bold ? 'bold ' : ''}${size}px system-ui, sans-serif`; context.textAlign = align;
          const value = String(text); if (width) context.fillText(value, x, y, width); else context.fillText(value, x, y);
        };
        const card = (x, y, width, height, color = 'rgba(30,41,59,.75)') => { context.fillStyle = color; context.strokeStyle = 'rgba(148,163,184,.2)'; context.lineWidth = 2; context.beginPath(); context.roundRect(x, y, width, height, 20); context.fill(); context.stroke(); };
        label('JellyTrack Rewind', 540, 150, 56, '#fff', 'center', true);
        label(tr('monthlyRecap', I18n.t('ui.last30DaysRecap')), 540, 200, 28, '#cbd5e1', 'center', false, 960);
        label(dateRange, 540, 240, 20, '#94a3b8', 'center');
        card(80, 310, 440, 160); card(560, 310, 440, 160);
        label(`${totalHours}h`, 300, 390, 52, '#34d399', 'center', true); label(tr('hoursWatched', 'Watched'), 300, 435, 22, '#94a3b8', 'center');
        label(data.totalPlays || 0, 780, 390, 52, '#60a5fa', 'center', true); label(tr('totalPlays', 'Total plays'), 780, 435, 22, '#94a3b8', 'center');
        label(tr('videoPodium', 'Media Podium'), 80, 540, 36, '#fff', 'left', true);
        media.slice(0, 3).forEach((item, index) => { const y = 580 + index * 120; card(80, y, 920, 100); label(index + 1, 130, y + 65, 42, ['#facc15', '#cbd5e1', '#d97706'][index], 'center', true); label(item.title, 190, y + 47, 26, '#f8fafc', 'left', true, 650); label(mediaType(item.type), 190, y + 80, 20, '#94a3b8'); label(`${Number(item.hours || 0).toFixed(1)}h`, 960, y + 60, 28, '#34d399', 'right', true); });
        if (leader) { card(80, 980, 920, 140, 'rgba(79,70,229,.3)'); label(tr('bestViewer', 'Best viewer'), 120, 1030, 22, '#a5b4fc'); label(leader.username, 120, 1075, 36, '#fff', 'left', true, 650); label(`${Math.round(leader.hours || 0)}h`, 960, 1055, 44, '#c084fc', 'right', true); }
        label(I18n.t('ui.generatedWithJellytrackForJellyfin'), 540, 1260, 18, '#64748b', 'center');
        const link = document.createElement('a'); link.download = `jellytrack_rewind_${new Date().toISOString().slice(0, 10)}.png`; link.href = canvas.toDataURL('image/png'); link.click();
        result(I18n.t('ui.infographicDownloaded'));
      } catch (error) { result(error.message, true); } finally { button.disabled = false; }
    });
    document.getElementById('btn-post-discord').addEventListener('click', () => {
      Modal.showAction({ title: I18n.t('ui.postToDiscord'), bodyHtml: `<p>${I18n.t('ui.sendThisRecapToTheConfiguredDiscord')}</p>`, confirmText: I18n.t('ui.post'), onConfirm: async () => {
        const button = document.getElementById('btn-post-discord'); if (button?.disabled) return false;
        if (button) button.disabled = true;
        try { const response = await API.postJSON('/api/newsletter/discord-post', {}); result(response.message || I18n.t('ui.recapPostedToDiscord')); }
        catch (error) { result(error.message, true); return false; }
        finally { if (button && !pageSignal.aborted) button.disabled = false; }
      } });
    });
  } catch (error) {
    if (!pageSignal.aborted) main.innerHTML = `<div class="empty-state" role="alert">${escape(error.message)}</div>`;
  }
}
