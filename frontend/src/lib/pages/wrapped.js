// Annual retrospective of one user.
export async function renderWrapped(app, userId) {
  const { State, Utils, I18n, API, Router, Toast } = app;
  const main = document.getElementById('app-main');
  const pageSignal = State.pageController.signal;
  const escape = Utils.escapeHtml;
  const t = (key, params = {}) => I18n.t(`wrapped.${key}`, params) || key;
  const search = new URLSearchParams(window.location.search);
  const year = Number(search.get('year')) || new Date().getFullYear();
  const filterType = ['Movies', 'TV', 'Music', 'Books'].includes(search.get('type')) ? search.get('type') : 'general';
  let currentSlide = 0, configOpen = false, timer;
  const cleanup = () => { clearTimeout(timer); document.body.classList.remove('wrapped-active'); };
  State.pageCleanups.push(cleanup);
  main.innerHTML = '<div class="skeleton" style="height:400px;max-width:680px;margin:2rem auto"></div>';
  try {
    const params = new URLSearchParams({ year: String(year) }); if (filterType !== 'general') params.set('type', filterType);
    const endpoint = userId === 'me' && search.get('combined') === '1' ? '/api/me/wrapped' : `/api/wrapped/${encodeURIComponent(userId)}`;
    const data = await API.getJSON(`${endpoint}?${params}`);
    if (pageSignal.aborted) return;
    document.body.classList.add('wrapped-active');
    const seconds = Number(data.totalSeconds) || 0, hours = Math.round(seconds / 3600);
    const noData = `<p class="wrapped-no-data">${t('noData')}</p>`;
    const dayKeys = ['sunday', 'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday'];
    const dayLabel = t(dayKeys[data.peakDay ?? 0]);
    const peakHour = data.totalPlays > 0 ? `${data.peakHour ?? 0}h` : 'N/A';
    const genres = data.topGenres || [], topGenre = genres[0]?.name || t('unknown');
    const duration = value => { const s = Number(value) || 0; return s >= 3600 ? `${Math.floor(s / 3600)}h ${Math.round(s % 3600 / 60)}m` : `${Math.round(s / 60)}m`; };
    const ranked = items => !items?.length ? noData : `<ol class="wrapped-ranked">${items.slice(0, 5).map((item, index) => `<li><i class="wrapped-rank-bar" aria-hidden="true" style="width:${Math.round(Number(item.seconds ?? Number(item.hours || 0) * 3600) / Math.max(1, Number(items[0].seconds ?? Number(items[0].hours || 0) * 3600)) * 100)}%"></i><b>${index + 1}</b><span>${escape(item.title)}${data.multiServer && item.serverId ? ` — ${escape((data.accounts || []).find(a => a.serverId === item.serverId)?.serverName || item.serverId)}` : ''}</span><small>${duration(item.seconds ?? Number(item.hours || 0) * 3600)}</small></li>`).join('')}</ol>`;
    const slides = [];
    const add = (title, subtitle, icon, content, theme) => slides.push({ title, subtitle, icon, content, theme });
    add(`JellyTrack Wrapped ${data.year || year}`, t('introSubtitle', { username: data.username }), 'play', `<p>${t('introContent')}</p><button class="btn btn-secondary wrapped-customize" data-wrapped-config>${window.JellyTrackNavigation.icon('filter')} ${t('customize')}</button>`, 'purple');
    add(t('totalTimeTitle'), t('totalTimeSubtitle'), 'clock', `<strong class="wrapped-number">${Utils.formatNumber(hours)}</strong><p>${t('hours')} ${t('streaming')}</p><p>${t('acrossSessions', { count: data.totalPlays || 0 })}</p>`, 'emerald');
    if (hours >= 24) add(t('totalTimeDays', { days: Math.floor(hours / 24), hours: hours % 24 }), t('totalTimeDaysDesc'), 'date', `<div class="wrapped-days-clock" aria-hidden="true"><i></i><span>${window.JellyTrackNavigation.icon("clock")}</span></div>`, 'cyan');
    const monthly = data.monthlyHours || [];
    const maxMonth = Math.max(0, ...monthly.map(item => Number(item.hours) || 0));
    add(t('monthlyTitle'), t('monthlySubtitle'), 'chart', monthly.length ? `<div class="wrapped-months">${monthly.map(item => `<div><span style="height:${maxMonth > 0 ? Math.max(0, Number(item.hours) / maxMonth * 100) : 0}%"><small>${Number(item.hours || 0).toFixed(1)}h</small></span><b>${t(item.name)}</b></div>`).join('')}</div>${maxMonth > 0 ? `<p>${t('bestMonth', { name: t(monthly.find(item => Number(item.hours) === maxMonth)?.name || 'jan'), hours: maxMonth.toFixed(1) })}</p>` : noData}` : noData, 'fuchsia');
    add(t('peakTitle'), t('peakSubtitle'), 'trending', `<strong class="wrapped-number">${peakHour}</strong><p>${data.totalPlays > 0 ? escape(t('peakContent', { bold: '', hour: peakHour, count: data.peakHourSessions ?? data.hourCounts?.[data.peakHour] ?? 0 })) : t('noData')}</p>`, 'orange');
    if (data.topDevice && data.topDevice !== 'N/A') add(t('topDevice'), t('topDeviceDesc', { device: data.topDevice }), 'headphones', `<strong class="wrapped-device wrapped-device-card">${escape(data.topDevice)}</strong>`, 'amber');
    add(t('genresTitle'), t('genresSubtitle'), 'star', genres.length ? `<p>${t('genreFirst')}</p><strong class="wrapped-device">${escape(topGenre)}</strong><ol class="wrapped-genres">${genres.map(item => `<li><span>${escape(item.name)}</span><div class="wrapped-genre-track"><i style="width:${Math.round(Number(item.count || 0) / Math.max(1, Number(genres[0].count || 0)) * 100)}%"></i></div><small>${item.count || 0}</small></li>`).join('')}</ol>` : noData, 'rose');
    add(t('dayTitle'), t('daySubtitle'), 'date', data.totalPlays > 0 ? `<strong class="wrapped-device">${dayLabel}</strong><p>${t('dayContent')}</p>` : noData, 'amber');
    add(t('pantheonTitle'), t('pantheonSubtitle'), 'star', ranked(data.topMedia || data.topMovies), 'indigo');
    if (data.topSeries?.length) add(t('bingeTitle'), t('bingeSubtitle'), 'tv', ranked(data.topSeries), 'blue');
    if (data.topTracks?.length || data.topMusic?.length) add(t('tracksTitle'), t('tracksSubtitle'), 'music', ranked(data.topTracks || data.topMusic), 'emerald');
    if (data.topArtists?.length) add(t('artistsTitle'), t('artistsSubtitle'), 'headphones', ranked(data.topArtists), 'violet');
    if (data.topAlbums?.length) add(t('albumsTitle'), t('albumsSubtitle'), 'star', ranked(data.topAlbums), 'rose');
    const categoryConfigs = [ ['movies', 'moviesTitle', 'moviesSubtitle', 'moviesLabel', 'film', 'red'], ['series', 'episodesTitle', 'episodesSubtitle', 'episodesLabel', 'tv', 'blue'], ['music', 'musicTitle', 'musicSubtitle', 'musicLabel', 'music', 'green'], ['books', 'booksTitle', 'booksSubtitle', 'booksLabel', 'book', 'yellow'] ];
    categoryConfigs.forEach(([key, title, subtitle, label, icon, theme]) => { const category = data.categories?.[key]; if (category?.totalSeconds > 0) add(t(title), t(subtitle), icon, `<strong class="wrapped-number">${Math.round(category.totalSeconds / 3600)}</strong><p>${t('hours')} ${t('ofLabel', { label: t(label) })}</p>${ranked(category.topMedia)}`, theme); });
    const shareCategories = [['movies', '🎬'], ['series', '📺'], ['music', '🎵'], ['books', '📚']].map(([key, glyph]) => ({ glyph, hours: Math.round(Number(data.categories?.[key]?.totalSeconds || 0) / 3600) })).filter(category => category.hours > 0);
    add(t('shareTitle'), t('shareSubtitle'), 'share', `<div class="wrapped-share-card"><p class="wrapped-share-year">${escape(t('introTitle', { year: data.year || year }))}</p><h3>${escape(data.username)}</h3><p class="wrapped-share-hours">${hours}h ${escape(t('streaming'))}</p><p>${escape(t('genreLabel', { genre: topGenre }))}</p><p>${escape(t('peakLabel', { hour: peakHour }))}</p><p>${escape(t('favDayLabel', { day: dayLabel }))}</p>${shareCategories.length ? `<div class="wrapped-share-categories">${shareCategories.map(category => `<span>${category.glyph} ${category.hours}h</span>`).join('')}</div>` : ''}</div><p class="wrapped-capture-hint">${escape(t('captureScreen'))}</p><button class="btn btn-primary" id="btn-share-wrapped">${I18n.t('ui.copySummary')}</button>`, 'share');
    const change = direction => { const next = Math.max(0, Math.min(slides.length - 1, currentSlide + direction)); if (next !== currentSlide) { currentSlide = next; render(); } };
    const schedule = () => { clearTimeout(timer); if (!pageSignal.aborted && !configOpen && !document.hidden && currentSlide < slides.length - 1) timer = setTimeout(() => change(1), 8000); };
    const configuration = () => {
      configOpen = true; clearTimeout(timer);
      const overlay = document.createElement('div'); overlay.className = 'wrapped-config'; overlay.setAttribute('role', 'dialog'); overlay.setAttribute('aria-modal', 'true'); overlay.setAttribute('aria-label', t('customize'));
      const years = data.availableYears?.length ? data.availableYears : [data.year || year];
      overlay.innerHTML = `<button class="btn btn-secondary wrapped-config-close" id="wrapped-config-close" aria-label="${I18n.t('common.close') || I18n.t('common.close')}">${window.JellyTrackNavigation.icon("close")}</button><div><h2>${t('customize')}</h2><label for="wrapped-year">${t('year')}</label><select class="form-input" id="wrapped-year">${years.map(value => `<option value="${value}" ${value === (data.year || year) ? 'selected' : ''}>${value}</option>`).join('')}</select><fieldset><legend>${t('type')}</legend><div class="wrapped-type-buttons">${[['general', 'all'], ['Movies', 'moviesLabel'], ['Music', 'musicLabel'], ['TV', 'tv'], ['Books', 'booksLabel']].map(([value, label]) => `<button class="btn ${filterType === value ? 'btn-primary' : 'btn-secondary'}" data-wrapped-type="${value}" aria-pressed="${filterType === value}">${t(label)}</button>`).join('')}</div></fieldset></div>`;
      main.querySelector('.wrapped-recovery').appendChild(overlay);
      const close = () => { configOpen = false; overlay.remove(); main.querySelector('[data-wrapped-config]')?.focus(); schedule(); };
      overlay.querySelector('#wrapped-config-close').addEventListener('click', close);
      const update = values => { const query = new URLSearchParams(window.location.search); for (const [key, value] of Object.entries(values)) { if (value === 'general') query.delete(key); else query.set(key, value); } Router.navigate(`${window.location.pathname}?${query}`); };
      overlay.querySelector('#wrapped-year').addEventListener('change', event => update({ year: event.target.value }));
      overlay.querySelectorAll('[data-wrapped-type]').forEach(button => button.addEventListener('click', () => update({ type: button.dataset.wrappedType })));
      overlay.addEventListener('keydown', event => {
        if (event.key === 'Escape') { event.stopPropagation(); close(); }
        if (event.key === 'Tab') { const focusable = Array.from(overlay.querySelectorAll('button, select')); const first = focusable[0], last = focusable.at(-1); if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last.focus(); } else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); } }
      });
      overlay.querySelector('#wrapped-config-close').focus();
    };
    const render = () => {
      const slide = slides[currentSlide];
      main.innerHTML = `<section class="wrapped-recovery wrapped-theme-${slide.theme}" aria-label="JellyTrack Wrapped ${data.year || year}">
        <div class="wrapped-progress" aria-label="${currentSlide + 1} / ${slides.length}">${slides.map((_, index) => `<span><i class="${index < currentSlide ? 'complete' : index === currentSlide ? 'playing' : ''}"></i></span>`).join('')}</div>
        <div class="wrapped-touch-zones"><button data-wrap-zone="-1" aria-label="${t('back')}"></button><button data-wrap-zone="1" aria-label="${t('next')}"></button></div>
        <article class="wrapped-slide" aria-live="polite"><span class="wrapped-icon" aria-hidden="true">${window.JellyTrackNavigation.icon(slide.icon)}</span><h2>${escape(slide.subtitle)}</h2><h1>${escape(slide.title)}</h1><div class="wrapped-slide-content">${slide.content}</div></article>
        <nav class="wrapped-controls"><button id="btn-wrap-prev" ${currentSlide === 0 ? 'disabled' : ''}>${window.JellyTrackNavigation.icon("chevronLeft")} ${t('back')}</button><div><span>${data.year || year} • ${escape(filterType.toUpperCase())}</span><small>${currentSlide + 1} / ${slides.length}</small><button id="wrapped-config-nav">${t('customize')}</button></div><button id="btn-wrap-next" ${currentSlide === slides.length - 1 ? 'disabled' : ''}>${t('next')} ${window.JellyTrackNavigation.icon("chevronRight")}</button></nav>
      </section>`;
      const close = () => Router.navigate(`/users/${encodeURIComponent(userId)}`);
      document.getElementById('btn-wrap-prev').addEventListener('click', () => change(-1));
      document.getElementById('btn-wrap-next').addEventListener('click', () => change(1));
      main.querySelectorAll('[data-wrap-zone]').forEach(zone => zone.addEventListener('click', () => change(Number(zone.dataset.wrapZone))));
      main.querySelectorAll('[data-wrapped-config], #wrapped-config-nav').forEach(button => button.addEventListener('click', configuration));
      document.getElementById('btn-share-wrapped')?.addEventListener('click', async () => {
        const summary = `JellyTrack Wrapped ${data.year || year} — ${data.username}\n${hours} ${t('hours')} • ${data.totalPlays || 0} ${I18n.t('dashboard.readings')}\n${topGenre} • ${dayLabel}`;
        try { await navigator.clipboard.writeText(summary); Toast.success(I18n.t('ui.summaryCopied')); } catch (error) { Toast.error(I18n.t('ui.cannotCopyTheSummary')); }
      });
      schedule();
    };
    const keyboard = event => { if (configOpen || event.target.closest('input, select, textarea, button')) return; if (event.key === 'ArrowRight') { event.preventDefault(); change(1); } else if (event.key === 'ArrowLeft') { event.preventDefault(); change(-1); } else if (event.key === 'Escape') Router.navigate(`/users/${encodeURIComponent(userId)}`); };
    const visibility = () => { main.querySelector('.wrapped-recovery')?.classList.toggle('wrapped-paused', document.hidden); schedule(); };
    document.addEventListener('keydown', keyboard); document.addEventListener('visibilitychange', visibility);
    State.pageCleanups.push(() => { document.removeEventListener('keydown', keyboard); document.removeEventListener('visibilitychange', visibility); });
    render();
  } catch (error) {
    cleanup(); if (!pageSignal.aborted) main.innerHTML = `<div class="empty-state" role="alert">${escape(error.message)}</div>`;
  }
}
