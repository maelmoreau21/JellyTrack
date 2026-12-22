// Dashboard: network and transcoding tab.
export function createNetworkTab(app, { pageSignal, filterParams }) {
  const { Utils, I18n, API, Toast, ChartHelper } = app;
  let latestRequest = 0;
  return async () => {
    const requestNumber = ++latestRequest;
    try {
      const params = filterParams();

      const [net, geo] = await Promise.all([
        API.getJSON(`/api/stats/network?${params.toString()}`),
        API.getJSON('/api/geo-stats').catch(error => ({ locations: [], error: error.message })),
      ]);

      if (pageSignal.aborted || requestNumber !== latestRequest) return;
      const container = document.getElementById('dash-network-container');
      if (!container) return;

      const stats = net.stats || { totalSessions: 0, directPlaySessions: 0, transcodeSessions: 0, directStreamSessions: 0, transcodePercent: 0, totalTranscodeDuration: 0 };
      const coupable = net.coupableTable || [];

      container.innerHTML = `
        <!-- 4 Network KPI Cards -->
        <div class="stat-grid-4">
          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${I18n.t('network.totalSessions') || 'Sessions totales'}</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><polygon points="10 8 16 12 10 16 10 8" fill="currentColor"/></svg>
            </div>
            <div class="stat-num metric-glow-cyan">${stats.totalSessions}</div>
            <div class="stat-desc text-emerald" style="font-weight:600;">${stats.directPlaySessions} DirectPlay</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${I18n.t('network.transcodeRate') || 'Taux de transcodage'}</span>
              <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21.5 2v6h-6M21.34 15.57a10 10 0 1 1-.57-8.38l5.67-5.67"/></svg>
            </div>
            <div class="stat-num metric-glow-amber">${stats.transcodePercent}%</div>
            <div class="stat-desc">${I18n.t('ui.countTranscodedPlays', { count: stats.transcodeSessions })}</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">DirectStream (Remux)</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="15" x="2" y="3" rx="2"/></svg>
            </div>
            <div class="stat-num metric-glow-blue">${stats.directStreamSessions}</div>
            <div class="stat-desc">${I18n.t('network.remuxed') || 'Conteneur modifié sans ré-encodage vidéo'}</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${I18n.t('network.transcodeDuration') || 'Durée de transcodage'}</span>
              <svg class="nav-icon text-rose" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>
            </div>
            <div class="stat-num metric-glow-rose">${Math.round((stats.totalTranscodeDuration || 0) / 3600)}h</div>
            <div class="stat-desc">${I18n.t('network.transcodeDurationDesc') || 'Temps machine cumulé'}</div>
          </div>
        </div>

        <!-- 2 Network Charts -->
        <div class="dash-grid-2">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('network.directVsTranscodeByHour') || 'DirectPlay vs Transcode par heure'}</div>
                <div class="card-subtitle">${I18n.t('network.directVsTranscodeByHourDesc') || 'Répartition temporelle des méthodes de flux'}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-net-transcode-hourly"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('network.transcodeByClient') || 'Transcodage par client'}</div>
                <div class="card-subtitle">${I18n.t('network.transcodeByClientDesc') || 'Pourcentage de sessions transcodées par application'}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-net-client-transcode"></canvas>
            </div>
          </div>
        </div>

        <!-- Tableau des Coupables -->
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">${I18n.t('network.mostTranscoded') || '🚨 Tableau des Coupables (Titres les plus transcodés)'}</div>
              <div class="card-subtitle">${I18n.t('network.mostTranscodedDesc') || 'Fichiers consommant le plus de ressources CPU/GPU avec motif identifié'}</div>
            </div>
          </div>
          <div style="padding:1rem; overflow-x:auto;">
            ${coupable.length > 0 ? `
              <table class="table-modern">
                <thead>
                  <tr>
                    <th>${I18n.t('network.colMedia') || 'Média'}</th>
                    <th>${I18n.t('network.colResolution') || 'Résolution'}</th>
                    <th style="text-align:center;">${I18n.t('network.colSessions') || 'Sessions'}</th>
                    <th style="text-align:center;">${I18n.t('network.colDuration') || 'Durée'}</th>
                    <th>${I18n.t('network.colCause') || 'Cause principale'}</th>
                    <th>${I18n.t('network.colClient') || 'Client principal'}</th>
                  </tr>
                </thead>
                <tbody>
                  ${coupable.map((row, i) => `
                    <tr>
                      <td>
                        <div style="display:flex; align-items:center; gap:0.5rem;">
                          <span style="font-size:0.75rem; color:var(--muted-foreground);">${i + 1}.</span>
                          <span style="font-weight:600;" title="${Utils.escapeHtml(row.fullTitle || row.title)}">${Utils.escapeHtml(row.title)}</span>
                        </div>
                      </td>
                      <td>
                        <span class="badge ${row.resolution === '4K' ? 'badge-warning' : 'badge-info'}" style="font-size:0.7rem;">${Utils.escapeHtml(row.resolution && row.resolution !== 'Unknown' ? row.resolution : I18n.t('common.unknown'))}</span>
                      </td>
                      <td style="text-align:center; font-weight:700;" class="metric-glow-amber">${row.count}</td>
                      <td style="text-align:center; font-size:0.8rem;">${row.durationMin} min</td>
                      <td>
                        <span class="badge badge-danger" style="font-size:0.72rem;">${Utils.escapeHtml(row.mainReason || 'Transcode')}</span>
                      </td>
                      <td>
                        <span style="font-size:0.8rem; color:var(--muted-foreground);">${Utils.escapeHtml(row.topClient || I18n.t('common.unknown'))}</span>
                      </td>
                    </tr>
                  `).join('')}
                </tbody>
              </table>
            ` : `<div class="text-muted-foreground text-sm" style="padding:1.5rem; text-align:center;">${I18n.t('ui.noTranscodedSessionInThisPeriod')}</div>`}
          </div>
        </div>

        <!-- Geographic Distribution -->
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">🌍 ${I18n.t('ui.whereConnectionsComeFrom')}</div>
              <div class="card-subtitle">${I18n.t('ui.locationOfRecordedClientIpAddresses')}</div>
            </div>
          </div>
          <div style="padding:1rem;">
            <div class="ranking-list">
              ${geo.error ? `<p role="status">${Utils.escapeHtml(geo.error)}</p>` : ''}
              ${geo.message ? `<p role="status">${Utils.escapeHtml(geo.message)}</p>` : ''}
              ${(geo.locations || []).slice(0, 10).map((loc, i) => `
                <div class="ranking-item">
                  <span class="ranking-badge">🌍</span>
                  <span class="ranking-name">${Utils.escapeHtml(loc.kind === 'local' ? I18n.t('ui.localNetwork') : loc.kind === 'missing' ? I18n.t('ui.locationNotRecorded') : [loc.city, loc.country].filter(Boolean).join(', '))}</span>
                  <span class="ranking-value">${loc.sessions || 0} ${I18n.t('charts.sessions')}</span>
                </div>
              `).join('') || `<div class="text-muted-foreground text-sm">${I18n.t('ui.noGeographicDataRecorded')}</div>`}
            </div>
          </div>
        </div>
      `;

      // Render Network Charts
      const hourly = net.hourlyData || [];
      if (hourly.length > 0) {
        const labels = hourly.map(h => h.hour || h.time || h.Hour || h.Time);
        const datasets = [
          { label: 'DirectPlay', data: hourly.map(h => h.DirectPlay != null ? h.DirectPlay : (h.directPlay || 0)), color: '#10b981' },
          { label: 'Transcode', data: hourly.map(h => h.Transcode != null ? h.Transcode : (h.transcode || 0)), color: '#f59e0b' },
          { label: 'DirectStream', data: hourly.map(h => h.DirectStream != null ? h.DirectStream : (h.directStream || 0)), color: '#3b82f6' },
        ];
        ChartHelper.renderStackedArea('chart-net-transcode-hourly', labels, datasets);
      } else {
        ChartHelper.showEmpty('chart-net-transcode-hourly', I18n.t('ui.noHourlyNetworkData'));
      }

      if (net.clientTranscodeData && net.clientTranscodeData.length > 0) {
        const labels = net.clientTranscodeData.map(c => c.name);
        const values = net.clientTranscodeData.map(c => c.transcodePercent || 0);
        ChartHelper.renderHorizontalBar('chart-net-client-transcode', labels, values, {
          backgroundColors: '#f97316',
          label: I18n.t('ui.transcoded'),
        });
      } else {
        ChartHelper.showEmpty('chart-net-client-transcode', I18n.t('ui.noClientTranscoding'));
      }
    } catch (e) {
      if (!pageSignal.aborted && requestNumber === latestRequest) {
        const container = document.getElementById('dash-network-container');
        if (container) container.innerHTML = `<div class="empty-state">${Utils.escapeHtml(e.message)}</div>`;
        Toast.error(e.message);
      }
    }
  };
}
