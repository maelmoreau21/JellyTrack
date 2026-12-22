// Dashboard: trending media and expected peaks.
export function createPredictions(app, { pageSignal }) {
  const { Utils, I18n, API } = app;
  return async () => {
    const container = document.getElementById('dash-predictions-container');
    if (!container) return;

    try {
      const preds = await API.getJSON('/api/predictions');
      if (pageSignal.aborted) return;
      const trending = preds.trendingMedia || [];
      const topPeaks = (preds.peakPredictions || []).slice(0, 10);
      const dayNames = Utils.weekdays();

      if (trending.length === 0 && topPeaks.length === 0) {
        container.innerHTML = '';
        return;
      }

      container.innerHTML = `
        <div class="dash-grid-2">
          ${trending.length > 0 ? `
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title" style="display:flex; align-items:center; gap:0.4rem;">
                    <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="23 6 13.5 15.5 8.5 10.5 1 18"/><polyline points="17 6 23 6 23 12"/></svg>
                    ${I18n.t('ui.emergingTrends')}
                  </div>
                  <div class="card-subtitle">${I18n.t('dashboard.trendingMediaDesc') || 'Titres en forte accélération de visionnage'}</div>
                </div>
              </div>
              <div class="ranking-list">
                ${trending.slice(0, 8).map((item, i) => `
                  <a href="/media/${encodeURIComponent(item.id || item.mediaId || item.jellyfinMediaId || '')}?serverId=${encodeURIComponent(item.serverId || '')}" data-link class="ranking-item">
                    <span class="ranking-badge">#${i + 1}</span>
                    <div class="ranking-name">
                      <span style="font-weight:700;">${Utils.escapeHtml(item.title)}</span>
                      <div style="font-size:0.72rem; color:var(--muted-foreground);">${item.mediaSubtitle ? `${Utils.escapeHtml(item.mediaSubtitle)} · ` : ''}${I18n.t('ui.countPlaysThisWeek', { count: item.currentWeekPlays || 0 })}</div>
                    </div>
                    <span class="badge ${item.growthPercent > 0 ? 'badge-success' : 'badge-info'}" style="font-size:0.72rem;">
                      ${item.growthPercent > 0 ? `+${Math.round(item.growthPercent * 10) / 10}%` : I18n.t('ui.new')}
                    </span>
                  </a>
                `).join('')}
              </div>
            </div>
          ` : ''}

          ${topPeaks.length > 0 ? `
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title" style="display:flex; align-items:center; gap:0.4rem;">
                    <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg>
                    ${I18n.t('ui.expectedPeakTimes')}
                  </div>
                  <div class="card-subtitle">${I18n.t('dashboard.peakPredictionsDesc') || 'Créneaux horaires de pointe anticipés par analyse EMA'}</div>
                </div>
              </div>
              <div style="display:flex; flex-direction:column; gap:0.6rem; padding:0.5rem 0;">
                ${topPeaks.map(peak => {
                  const maxPred = topPeaks[0]?.predictedSessions || 1;
                  const barW = Math.round((peak.predictedSessions / maxPred) * 100);
                  const isHighConf = peak.confidence >= 70;
                  return `
                    <div style="display:flex; align-items:center; gap:0.6rem; font-size:0.75rem;">
                      <span style="width:40px; font-weight:700; color:var(--muted-foreground);">${dayNames[peak.dayOfWeek] || '?'}</span>
                      <span style="width:35px; color:var(--muted-foreground);">${String(peak.hour).padStart(2, '0')}h</span>
                      <div style="flex:1; height:18px; border-radius:999px; background:rgba(148, 163, 184, 0.15); overflow:hidden; position:relative;">
                        <div style="height:100%; width:${barW}%; border-radius:999px; background:${isHighConf ? '#f59e0b' : 'rgba(245, 158, 11, 0.5)'}; transition:width 0.4s ease;"></div>
                        <span style="position:absolute; right:8px; top:1px; font-size:0.68rem; font-weight:700;">${I18n.t('ui.countStreams', { count: Math.round(peak.predictedSessions) })}</span>
                      </div>
                      <span class="badge ${isHighConf ? 'badge-success' : 'badge-info'}" style="font-size:0.68rem; width:45px; text-align:center;">${peak.confidence}%</span>
                    </div>
                  `;
                }).join('')}
              </div>
            </div>
          ` : ''}
        </div>
      `;
      if (topPeaks.length) {
        const note = document.createElement('p'); note.className = 'card-footnote'; note.textContent = I18n.t('dashboard.predictionBasis');
        container.querySelectorAll('.card').item(container.querySelectorAll('.card').length - 1)?.appendChild(note);
      }
    } catch (e) {}
  };
}
