// Dashboard: detailed analysis tab.
export function createAnalyticsTab(app, { pageSignal, filterParams, heatmapURL, historyURL }) {
  const { State, Utils, I18n, API, Router, Toast, Modal, ChartHelper } = app;
  let latestRequest = 0;
  return async () => {
    const requestNumber = ++latestRequest;
    try {
      const params = filterParams();

      const [gran, deep] = await Promise.all([
        API.getJSON(`/api/stats/granular?${params.toString()}`),
        API.getJSON(`/api/stats/deep?${params.toString()}`),
      ]);

      if (pageSignal.aborted || requestNumber !== latestRequest) return;
      const granContainer = document.getElementById('dash-granular-container');
      if (granContainer) {
        // Process Heatmap 7x24 Matrix
        const hmData = gran.heatmapData || [];
        let maxCellVal = 0;
        hmData.forEach(c => {
          const v = Number(c.views || c.value || c.Views || c.Value || 0);
          if (v > maxCellVal) maxCellVal = v;
        });

        const cellMap = new Map();
        hmData.forEach(c => {
          const d = c.DayOfWeek != null ? c.DayOfWeek : (c.day != null ? c.day : c.Day);
          const h = c.Hour != null ? c.Hour : c.hour;
          const v = Number(c.views || c.value || c.Views || c.Value || 0);
          cellMap.set(`${d}-${h}`, v);
        });

        const frenchDays = [1, 2, 3, 4, 5, 6, 0].map(dow => ({ dow, name: new Intl.DateTimeFormat(State.locale, { weekday: 'short', timeZone: 'UTC' }).format(new Date(Date.UTC(2023, 0, 1 + dow))) }));

        const getHeatmapColor = (count) => {
          if (!count || count <= 0) return 'rgba(148, 163, 184, 0.1)';
          const ratio = maxCellVal > 0 ? count / maxCellVal : 0;
          if (ratio <= 0.25) return '#0e4429';
          if (ratio <= 0.5) return '#006d32';
          if (ratio <= 0.75) return '#26a641';
          return '#39d353';
        };

        // Process Abandonment Segments
        const rawSegments = gran.dropSegments || [];
        const segMap = {
          skipped: { label: I18n.t('ui.skipped10'), color: '#ef4444', val: 0 },
          abandoned: { label: I18n.t('ui.abandoned1050'), color: '#f97316', val: 0 },
          almost: { label: I18n.t('ui.almostWatched5080'), color: '#eab308', val: 0 },
          finished: { label: I18n.t('ui.finished80'), color: '#22c55e', val: 0 },
        };
        rawSegments.forEach(s => {
          if (segMap[s.name]) segMap[s.name].val = Number(s.value || 0);
        });
        const totalDrop = Object.values(segMap).reduce((acc, s) => acc + s.val, 0);

        window.openAttendanceDrilldown = async (day, hour, dayName, count) => {
          if (count === 0) return;
          try {
            const detail = await API.getJSON(heatmapURL(`day=${day}&hour=${hour}`));
            const sessions = detail.sessions || [];
            Modal.showAction({
              title: `${dayName} — ${hour}h00 (${count} ${I18n.t('charts.sessions')})`,
              bodyHtml: sessions.length > 0 ? `
                <div class="ranking-list" style="max-height:360px; overflow-y:auto;">
                  ${sessions.map(s => `
                    <div class="ranking-item" style="padding:0.6rem 0.75rem; border-radius:var(--radius-sm); background:var(--surface-nested); margin-bottom:0.4rem;">
                      <div style="width:28px; height:28px; border-radius:999px; background:rgba(99, 102, 241, 0.15); color:#6366f1; display:flex; align-items:center; justify-content:center; font-weight:700; font-size:0.75rem; flex-shrink:0;">
                        ${(s.username || '?').charAt(0).toUpperCase()}
                      </div>
                      <div class="ranking-name" style="flex:1; min-width:0;">
                        <div style="display:flex; align-items:center; gap:0.4rem;">
                          <span style="font-weight:700;">${Utils.escapeHtml(s.username || 'Utilisateur')}</span>
                          <span class="badge ${s.playMethod === 'DirectPlay' ? 'badge-success' : 'badge-warning'}" style="font-size:0.65rem;">${Utils.escapeHtml(s.playMethod || 'Stream')}</span>
                        </div>
                        <div style="font-size:0.8rem; color:var(--foreground); margin-top:0.15rem; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">
                          ${Utils.escapeHtml(s.mediaTitle || I18n.t('ui.media'))}
                        </div>
                        <div style="font-size:0.7rem; color:var(--muted-foreground); margin-top:0.1rem;">
                          ${s.durationMin || 0} min • ${Utils.escapeHtml(s.clientName || 'Client')} • ${s.startedAt ? new Date(s.startedAt).toLocaleTimeString(State.locale, { hour: '2-digit', minute: '2-digit' }) : ''}
                        </div>
                      </div>
                    </div>
                  `).join('')}
                </div>
              ` : `<p class="text-muted-foreground text-sm">${I18n.t('ui.noSessionInThisTimeSlot')}</p>`,
              confirmText: I18n.t('ui.viewLogs'),
              cancelText: I18n.t('ui.close'),
              onConfirm: () => Router.navigate(historyURL(`hour=${hour}`)),
            });
          } catch (err) {
            Toast.error(I18n.t('ui.theDetailsCouldNotBeLoaded'));
          }
        };

        granContainer.innerHTML = `
          <!-- Row 1: Daily Plays & Plays by Library -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('granular.playsPerDay')}</div>
                  <div class="card-subtitle">${I18n.t('ui.totalPlaysStartedEachDay')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-per-day"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('dashboard.libraryPlays')}</div>
                  <div class="card-subtitle">${I18n.t('ui.dailyBreakdownByMediaCategory')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-by-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 2: Daily Duration & Duration by Library -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.viewingTimePerDay')}</div>
                  <div class="card-subtitle">${I18n.t('ui.totalTimeWatchedEachDayHours')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-per-day"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('granular.durationByLibTitle')}</div>
                  <div class="card-subtitle">${I18n.t('ui.timePerLibraryDayByDay')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-by-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 3: Hourly Averages -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.playsByHour')}</div>
                  <div class="card-subtitle">${I18n.t('ui.playsStartedInEachHour')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-hourly-avg"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.timeByHour')}</div>
                  <div class="card-subtitle">${I18n.t('ui.totalTimeWatchedInEachHour')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-hourly-avg"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 4: Attendance Heatmap 7x24 -->
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('ui.hourlyAttendanceGrid7d24h')}</div>
                <div class="card-subtitle">${I18n.t('ui.attendanceByDayAndHourClick')}</div>
              </div>
            </div>
            <div class="attendance-heatmap-container" style="padding:1rem;">
              <table class="attendance-table">
                <thead>
                  <tr>
                    <th class="attendance-row-lbl" style="width:70px;"></th>
                    ${Array.from({ length: 24 }, (_, h) => `<th class="attendance-th">${h}h</th>`).join('')}
                  </tr>
                </thead>
                <tbody>
                  ${frenchDays.map(fd => `
                    <tr>
                      <td class="attendance-row-lbl">${fd.name}</td>
                      ${Array.from({ length: 24 }, (_, h) => {
                        const count = cellMap.get(`${fd.dow}-${h}`) || 0;
                        const bg = getHeatmapColor(count);
                        return `<td class="attendance-cell" style="background:${bg};" title="${I18n.t('ui.dayAtHour00CountSession', { day: fd.name, hour: h, count })}" tabindex="0" role="button" data-attendance-day="${fd.dow}" data-attendance-hour="${h}" data-attendance-name="${Utils.escapeHtml(fd.name)}" data-attendance-count="${count}"></td>`;
                      }).join('')}
                    </tr>
                  `).join('')}
                </tbody>
              </table>
              <div class="heatmap-legend" style="padding-top:0.5rem;">
                <span>${I18n.t('charts.less')}</span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:rgba(148, 163, 184, 0.1);"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#0e4429;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#006d32;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#26a641;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#39d353;"></span>
                <span>${I18n.t('charts.more')}</span>
              </div>
            </div>
          </div>

          <!-- Row 5: Completion & Abandon Segments -->
          <div class="dash-grid-2">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">Segments d'abandon</div>
                  <div class="card-subtitle">${I18n.t('ui.sessionsByCompletionRange')}</div>
                </div>
              </div>
              <div style="padding:1.25rem; display:flex; flex-direction:column; gap:0.9rem;">
                ${Object.values(segMap).map(seg => {
                  const pct = totalDrop > 0 ? Math.round((seg.val / totalDrop) * 100) : 0;
                  return `
                    <div>
                      <div style="display:flex; justify-content:space-between; font-size:0.8rem; margin-bottom:0.3rem;">
                        <span style="font-weight:600;">${seg.label}</span>
                        <span style="color:var(--muted-foreground); font-family:monospace;">${seg.val} (${pct}%)</span>
                      </div>
                      <div style="height:8px; background:var(--surface-nested, rgba(148,163,184,0.2)); border-radius:999px; overflow:hidden;">
                        <div style="height:100%; border-radius:999px; width:${pct}%; background:${seg.color}; transition:width 0.4s ease;"></div>
                      </div>
                    </div>
                  `;
                }).join('')}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.completionRateByLibrary')}</div>
                  <div class="card-subtitle">${I18n.t('ui.averageShareWatchedBeforeStopping')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-avg-completion-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 6: Worst Completion & Audio & Subtitles -->
          <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 300px), 1fr)); gap:1.25rem;">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.mostAbandonedTitles')}</div>
                  <div class="card-subtitle">${I18n.t('ui.contentStoppedEarlyByViewers')}</div>
                </div>
              </div>
              <div class="ranking-list" style="padding:0.5rem 1rem 1rem;">
                ${(gran.topAbandoned || []).map((m, i) => `
                  <a href="${m.mediaId ? `/media/${m.mediaId}` : '#'}" class="ranking-item">
                    <span class="ranking-badge" style="background:rgba(239, 68, 68, 0.15); color:#ef4444;">#${i + 1}</span>
                    <div class="ranking-name">
                      <span style="font-weight:700;" title="${Utils.escapeHtml(m.fullTitle || m.title)}">${Utils.escapeHtml(m.title)}</span>
                      <div style="font-size:0.72rem; color:var(--muted-foreground);">${I18n.t('ui.countAbandonedPercentWatched', { count: m.count || 0, percent: m.completion || 0 })}</div>
                    </div>
                    <span class="badge badge-danger" style="font-size:0.72rem;">${m.completion || 0}%</span>
                  </a>
                `).join('') || `<div class="text-muted-foreground text-sm" style="padding:1rem;">${I18n.t('ui.noEarlyStopRecorded')}</div>`}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.mostUsedAudioTracks')}</div>
                  <div class="card-subtitle">${I18n.t('ui.codecsAndLanguagesOfAudioStreams')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-audio-breakdown"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.subtitlesUsed')}</div>
                  <div class="card-subtitle">${I18n.t('ui.subtitleLanguagesAndFormats')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-subtitles-breakdown"></canvas>
              </div>
            </div>
          </div>
        `;

        const takeCard = id => granContainer.querySelector(`#${id}`)?.closest('.chart-card, .card');
        const originalCards = Array.from(granContainer.querySelectorAll('.chart-card, .card'));
        const attendanceCard = granContainer.querySelector('.attendance-heatmap-container')?.closest('.card');
        attendanceCard?.classList.add('attendance-card');
        const segmentCard = originalCards.find(card => card.textContent.includes("Segments d'abandon"));
        const abandonedCard = granContainer.querySelector('.ranking-list')?.closest('.card');
        segmentCard.querySelector('div[style*="padding:1.25rem"]').innerHTML = '<div class="chart-wrap" style="height:300px"><canvas id="chart-abandon-segments"></canvas></div>';
        for (const [index, link] of Array.from(abandonedCard.querySelectorAll('a')).entries()) {
          const item = (gran.topAbandoned || [])[index];
          if (!item) continue;
          link.href = item.mediaId ? `/media/${encodeURIComponent(item.mediaId)}` : `/media?q=${encodeURIComponent(item.fullTitle || item.title)}`;
          link.setAttribute('data-link', '');
          const progress = document.createElement('div');
          progress.className = 'historical-completion-track';
          progress.innerHTML = `<span style="width:${Math.max(0, Math.min(100, item.completion || 0))}%"></span>`;
          link.appendChild(progress);
        }
        const pairs = [
          [takeCard('chart-plays-per-day'), takeCard('chart-duration-per-day')],
          [takeCard('chart-plays-by-lib'), takeCard('chart-duration-by-lib')],
          [takeCard('chart-plays-hourly-avg'), takeCard('chart-duration-hourly-avg')],
          [attendanceCard, takeCard('chart-avg-completion-lib')],
          [segmentCard, abandonedCard],
          [takeCard('chart-audio-breakdown'), takeCard('chart-subtitles-breakdown')],
        ];
        const fragment = document.createDocumentFragment();
        pairs.forEach(cards => {
          const row = document.createElement('div'); row.className = 'dash-grid-2';
          cards.filter(Boolean).forEach(card => row.appendChild(card)); fragment.appendChild(row);
        });
        granContainer.replaceChildren(fragment);
        const segments = Object.entries(segMap).map(([name, segment]) => ({ ...segment, name }));
        if (totalDrop > 0) ChartHelper.renderDoughnut('chart-abandon-segments', segments.map(s => I18n.t(`granular.${s.name}`) || s.label), segments.map(s => s.val), {
          colors: segments.map(s => s.color), onClick: index => Router.navigate(historyURL(`completion=${encodeURIComponent(segments[index].name)}`)),
        });
        else ChartHelper.showEmpty('chart-abandon-segments', I18n.t('common.noData'));
        const cardKeys = {
          'chart-plays-per-day': ['playsPerDay', 'playsPerDayDesc'], 'chart-duration-per-day': ['durationPerDay', 'durationPerDayDesc'],
          'chart-plays-by-lib': ['playsByLibTitle', 'playsByLibDesc'], 'chart-duration-by-lib': ['durationByLibTitle', 'durationByLibDesc'],
          'chart-plays-hourly-avg': ['playsHourlyAvg', 'playsHourlyAvgDesc'], 'chart-duration-hourly-avg': ['durationHourlyAvg', 'durationHourlyAvgDesc'],
          'chart-avg-completion-lib': ['avgCompletionByLib', 'avgCompletionByLibDesc'], 'chart-audio-breakdown': ['audioBreakdown', 'audioBreakdownDesc'],
          'chart-subtitles-breakdown': ['subtitles', 'subtitlesDesc'], 'chart-abandon-segments': ['abandonSegments', 'abandonSegmentsDesc'],
        };
        const localizeCard = (card, namespace, keys) => {
          if (!card) return;
          keys.forEach((key, index) => { const target = card.querySelector(index ? '.card-subtitle' : '.card-title'); if (target) target.textContent = I18n.t(`${namespace}.${key}`) || target.textContent; });
        };
        Object.entries(cardKeys).forEach(([id, keys]) => localizeCard(takeCard(id), 'granular', keys));
        localizeCard(attendanceCard, 'granular', ['attendanceHeatmap', 'attendanceHeatmapDesc']);
        localizeCard(abandonedCard, 'granular', ['worstCompletion', 'worstCompletionDesc']);

        // Palette for multi-series
        const palette = ['#38bdf8', '#22c55e', '#f59e0b', '#a855f7', '#ec4899', '#6366f1', '#14b8a6', '#f43f5e'];
        const libraryLabel = name => name === 'Unknown' ? (I18n.t('granular.unassignedLibrary') || 'Bibliothèque non renseignée') : name;

        // 1. Chart: Plays per day
        const dailyData = gran.dailyData || [];
        if (dailyData.length > 0) {
          const labels = dailyData.map(d => d.time);
          const data = dailyData.map(d => Number(d.totalPlays || 0));
          ChartHelper.renderBar('chart-plays-per-day', labels, data, { label: I18n.t('granular.playsPerDay'), backgroundColors: '#38bdf8', onClick: index => Router.navigate(historyURL(`dateFrom=${encodeURIComponent(dailyData[index].time)}&dateTo=${encodeURIComponent(dailyData[index].time)}`)) });
        } else {
          ChartHelper.showEmpty('chart-plays-per-day', I18n.t('ui.noDailyPlays'));
        }

        // 2. Chart: Plays by library
        if (dailyData.length > 0 && gran.collections && gran.collections.length > 0) {
          const labels = dailyData.map(d => d.time);
          const datasets = gran.collections.map((col, idx) => ({
            label: libraryLabel(col),
            data: dailyData.map(d => Number(d[`${col}_plays`] || 0)),
            color: palette[idx % palette.length],
          }));
          ChartHelper.renderStackedBar('chart-plays-by-lib', labels, datasets, { onClick: (index, label, datasetIndex) => Router.navigate(historyURL(`library=${encodeURIComponent(gran.collections[datasetIndex])}&dateFrom=${encodeURIComponent(dailyData[index].time)}&dateTo=${encodeURIComponent(dailyData[index].time)}`)) });
        } else {
          ChartHelper.showEmpty('chart-plays-by-lib', I18n.t('ui.noDataByLibrary'));
        }

        // 3. Chart: Duration per day
        if (dailyData.length > 0) {
          const labels = dailyData.map(d => d.time);
          const data = dailyData.map(d => Number(d.totalDuration || 0));
          ChartHelper.renderArea('chart-duration-per-day', labels, data, { label: I18n.t('granular.durationPerDay'), color: '#a855f7', isHours: true, onClick: index => Router.navigate(historyURL(`dateFrom=${encodeURIComponent(dailyData[index].time)}&dateTo=${encodeURIComponent(dailyData[index].time)}`)) });
        } else {
          ChartHelper.showEmpty('chart-duration-per-day', I18n.t('ui.noRecordedDuration'));
        }

        // 4. Chart: Duration by library
        if (dailyData.length > 0 && gran.collections && gran.collections.length > 0) {
          const labels = dailyData.map(d => d.time);
          const datasets = gran.collections.map((col, idx) => ({
            label: libraryLabel(col),
            data: dailyData.map(d => Number(d[`${col}_duration`] || 0)),
            color: palette[idx % palette.length],
          }));
          ChartHelper.renderStackedBar('chart-duration-by-lib', labels, datasets, { isHours: true, onClick: (index, label, datasetIndex) => Router.navigate(historyURL(`library=${encodeURIComponent(gran.collections[datasetIndex])}&dateFrom=${encodeURIComponent(dailyData[index].time)}&dateTo=${encodeURIComponent(dailyData[index].time)}`)) });
        } else {
          ChartHelper.showEmpty('chart-duration-by-lib', I18n.t('ui.noDataByLibrary'));
        }

        // 5. Chart: Plays hourly avg
        const hourlyData = gran.hourlyData || [];
        if (hourlyData.length > 0) {
          const labels = hourlyData.map(h => h.time);
          const data = hourlyData.map(h => Number(h.plays || 0));
          ChartHelper.renderBar('chart-plays-hourly-avg', labels, data, { label: 'Lectures', backgroundColors: '#eab308' });
        } else {
          ChartHelper.showEmpty('chart-plays-hourly-avg', I18n.t('ui.noHourlyData'));
        }

        // 6. Chart: Duration hourly avg
        if (hourlyData.length > 0) {
          const labels = hourlyData.map(h => h.time);
          const data = hourlyData.map(h => Number(h.duration || 0));
          ChartHelper.renderArea('chart-duration-hourly-avg', labels, data, { label: I18n.t('ui.totalTimeH'), color: '#22c55e', isHours: true });
        } else {
          ChartHelper.showEmpty('chart-duration-hourly-avg', I18n.t('ui.noHourlyData'));
        }

        // 7. Chart: Average completion by lib
        const dropOff = gran.dropOffData || [];
        if (dropOff.length > 0) {
          const labels = dropOff.map(d => libraryLabel(d.time) || 'Bibliothèque');
          const values = dropOff.map(d => Number(d.completion || 0));
          ChartHelper.renderHorizontalBar('chart-avg-completion-lib', labels, values, {
            backgroundColors: '#8b5cf6',
            label: I18n.t('granular.completionPct'),
            onClick: index => Router.navigate(historyURL(`library=${encodeURIComponent(dropOff[index].time)}`)),
          });
        } else {
          ChartHelper.showEmpty('chart-avg-completion-lib', I18n.t('ui.noCompletionData'));
        }

        // 8. Chart: Audio breakdown
        const audio = gran.audioData || deep.audioChartData || [];
        if (audio.length > 0 && audio.some(a => (a.value || 0) > 0)) {
          const labels = audio.map(a => a.name || I18n.t('common.unknown'));
          const values = audio.map(a => Number(a.value || 0));
          ChartHelper.renderDoughnut('chart-audio-breakdown', labels, values, { isHours: false, onClick: index => Router.navigate(historyURL(`audio=${encodeURIComponent(audio[index].name)}`)) });
        } else {
          ChartHelper.showEmpty('chart-audio-breakdown', I18n.t('ui.noRecordedAudioTrack'));
        }

        // 9. Chart: Subtitles breakdown
        const subs = gran.subtitleData || deep.subtitleChartData || [];
        if (subs.length > 0 && subs.some(s => (s.value || 0) > 0)) {
          const labels = subs.map(s => s.name || 'Désactivé');
          const values = subs.map(s => Number(s.value || 0));
          ChartHelper.renderDoughnut('chart-subtitles-breakdown', labels, values, { isHours: false, onClick: index => Router.navigate(historyURL(`subtitle=${encodeURIComponent(subs[index].name)}`)) });
        } else {
          ChartHelper.showEmpty('chart-subtitles-breakdown', I18n.t('ui.noSubtitlesUsed'));
        }
      }

      const deepContainer = document.getElementById('dash-deep-insights-container');
      if (deepContainer) {
        const cat = deep.categorized || {};
        const movies = cat.movie || [];
        const series = cat.series || [];
        const albums = cat.album || [];
        const books = cat.book || [];

        const renderMediaCategoryCard = (title, items, emptyText) => `
          <div class="card">
            <div class="card-header" style="padding-bottom:0.5rem;">
              <div class="card-title" style="font-size:0.95rem;">${title}</div>
            </div>
            <div style="padding:0.5rem 0.75rem 0.75rem; display:flex; flex-direction:column; gap:0.4rem;">
              ${items.length === 0 ? `<div class="text-muted-foreground text-xs" style="padding:0.5rem;">${emptyText}</div>` : ''}
              ${items.map((m, i) => `
                <a class="category-media-item" href="/media?q=${encodeURIComponent(m.title)}" data-link>
                  <div style="display:flex; align-items:center; gap:0.4rem; overflow:hidden;">
                    <span style="font-size:0.75rem; color:var(--muted-foreground); width:16px;">${i + 1}.</span>
                    <span style="font-size:0.82rem; font-weight:600; white-space:nowrap; overflow:hidden; text-overflow:ellipsis;" title="${Utils.escapeHtml(m.title)}">${Utils.escapeHtml(m.title)}</span>
                  </div>
                  <span class="badge badge-secondary" style="font-size:0.7rem; font-family:monospace; shrink-0;">${m.plays} ${I18n.t('deepInsights.views')} · ${m.duration}h</span>
                </a>
              `).join('')}
            </div>
          </div>
        `;

        deepContainer.innerHTML = `
          <!-- Categorized Top Media Cards (4 cards) -->
          <div style="display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:1rem; margin-bottom:1.25rem;">
            ${renderMediaCategoryCard(I18n.t('deepInsights.topMovies'), movies, I18n.t('deepInsights.noMovies'))}
            ${renderMediaCategoryCard(I18n.t('deepInsights.topSeries'), series, I18n.t('deepInsights.noSeries'))}
            ${renderMediaCategoryCard(I18n.t('deepInsights.topAlbums'), albums, I18n.t('deepInsights.noAlbums'))}
            ${renderMediaCategoryCard(I18n.t('deepInsights.topBooks'), books, I18n.t('deepInsights.noBooks'))}
          </div>

          <!-- Top Genres -->
          ${(deep.topGenres || []).length > 0 ? `
            <div class="card" style="margin-bottom:1.25rem;">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('deepInsights.topGenres') || 'Top Genres'}</div>
                  <div class="card-subtitle">${I18n.t('deepInsights.genresDesc') || 'Styles et catégories les plus visionnés'}</div>
                </div>
              </div>
              <div style="padding:1rem;">
                <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap:1rem;">
                  ${deep.topGenres.map((g, i) => {
                    const maxP = deep.topGenres[0]?.plays || 1;
                    const pct = Math.round((g.plays / maxP) * 100);
                    const genreColors = ['#38bdf8', '#22c55e', '#a855f7', '#f59e0b', '#ec4899', '#06b6d4', '#eab308', '#ef4444', '#6366f1', '#14b8a6'];
                    const col = genreColors[i % genreColors.length];
                    return `
                      <a href="/media/all?genre=${encodeURIComponent(g.name)}" data-link style="display:flex; align-items:center; gap:0.6rem; font-size:0.8rem;">
                        <span style="width:20px; text-align:right; color:var(--muted-foreground);">${i + 1}.</span>
                        <div style="flex:1; min-width:0;">
                          <div style="display:flex; justify-content:space-between; margin-bottom:0.25rem;">
                            <span style="font-weight:600; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">${Utils.escapeHtml(g.name)}</span>
                            <span style="font-size:0.75rem; color:var(--muted-foreground); margin-left:0.5rem; font-family:monospace;">${g.plays} v. · ${g.duration}h</span>
                          </div>
                          <div style="height:6px; background:var(--surface-nested, rgba(148,163,184,0.2)); border-radius:999px; overflow:hidden;">
                            <div style="height:100%; border-radius:999px; width:${pct}%; background:${col}; transition:width 0.4s ease;"></div>
                          </div>
                        </div>
                      </a>
                    `;
                  }).join('')}
                </div>
              </div>
            </div>
          ` : ''}

          <!-- Top Clients & Stream Methods -->
          <div class="dash-grid-2" style="margin-bottom:1.25rem;">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('deepInsights.topClients') || 'Top Clients'}</div>
                  <div class="card-subtitle">${I18n.t('deepInsights.topClientsDesc') || 'Applications de lecture les plus sollicitées'}</div>
                </div>
              </div>
              <div class="ranking-list" style="padding:0.75rem 1rem 1rem;">
                ${(deep.topClients || []).map((c, i) => `
                  <a href="${historyURL(`client=${encodeURIComponent(c.clientName || '')}`)}" data-link class="ranking-item">
                    <span class="ranking-badge">#${i + 1}</span>
                    <span class="ranking-name">${Utils.escapeHtml(c.clientName || '?')}</span>
                    <span class="ranking-value font-mono">${c.count} ${I18n.t('charts.sessions')}</span>
                  </a>
                `).join('') || `<div class="text-muted-foreground text-sm" style="padding:1rem;">${I18n.t('ui.noRecordedClient')}</div>`}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.playbackMethods')}</div>
                  <div class="card-subtitle">DirectPlay vs DirectStream vs Transcode</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-stream-methods"></canvas>
              </div>
            </div>
          </div>

          <!-- Pro Telemetry: Resolution & Devices -->
          <div class="dash-grid-2" style="margin-bottom:1.25rem;">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.resolutions')}</div>
                  <div class="card-subtitle">${I18n.t('ui.videoQualityPlayed4k1080p720p')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-resolution-matrix"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${I18n.t('ui.devices')}</div>
                  <div class="card-subtitle">${I18n.t('ui.modelsOfThePlaybackDevices')}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-device-ecosystem"></canvas>
              </div>
            </div>
          </div>

          <!-- Key Figures (Acteurs, Réalisateurs, Studios) -->
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${I18n.t('ui.leadingActorsDirectorsAndStudios')}</div>
                <div class="card-subtitle">${I18n.t('ui.mostWatchedPeopleOnYourServer')}</div>
              </div>
            </div>
            <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap:1rem; padding:1rem;">
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${I18n.t('deepInsights.topActors') || 'Top Acteurs'}</h4>
                <div class="ranking-list">
                  ${(deep.topActors || []).slice(0, 5).map((a, i) => `
                    <div class="ranking-item">
                      <span class="ranking-badge">#${i + 1}</span>
                      <span class="ranking-name">${Utils.escapeHtml(a.name)}</span>
                      <span class="ranking-value">${I18n.t('ui.countMovies', { count: a.count })}</span>
                    </div>
                  `).join('') || `<div class="text-muted-foreground text-sm">${I18n.t('common.noData')}</div>`}
                </div>
              </div>
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${I18n.t('deepInsights.topDirectors') || 'Top Réalisateurs'}</h4>
                <div class="ranking-list">
                  ${(deep.topDirectors || []).slice(0, 5).map((d, i) => `
                    <div class="ranking-item">
                      <span class="ranking-badge">#${i + 1}</span>
                      <span class="ranking-name">${Utils.escapeHtml(d.name)}</span>
                      <span class="ranking-value">${I18n.t('ui.countMovies', { count: d.count })}</span>
                    </div>
                  `).join('') || `<div class="text-muted-foreground text-sm">${I18n.t('common.noData')}</div>`}
                </div>
              </div>
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${I18n.t('deepInsights.topStudios') || 'Top Studios'}</h4>
                <div class="ranking-list">
                  ${(deep.topStudios || []).slice(0, 5).map((s, i) => `
                    <div class="ranking-item">
                      <span class="ranking-badge">#${i + 1}</span>
                      <span class="ranking-name">${Utils.escapeHtml(s.name)}</span>
                      <span class="ranking-value">${I18n.t('ui.countTitles', { count: s.count })}</span>
                    </div>
                  `).join('') || `<div class="text-muted-foreground text-sm">${I18n.t('common.noData')}</div>`}
                </div>
              </div>
            </div>
          </div>
        `;

        const extraFigures = Array.from(deepContainer.children).at(-1);
        const deepAudioRow = document.createElement('div'); deepAudioRow.className = 'dash-grid-2'; deepAudioRow.style.marginBottom = '1.25rem';
        deepAudioRow.innerHTML = ['audio', 'subtitle'].map(kind => `<div class="chart-card"><div class="card-header"><div class="card-title-group"><div class="card-title">${I18n.t(kind === 'audio' ? 'granular.audioBreakdown' : 'granular.subtitles')}</div><div class="card-subtitle">${I18n.t(kind === 'audio' ? 'granular.audioBreakdownDesc' : 'granular.subtitlesDesc')}</div></div></div><div class="chart-wrap" style="height:300px"><canvas id="chart-deep-${kind}"></canvas></div></div>`).join('');
        deepContainer.insertBefore(deepAudioRow, extraFigures);
        ['audio', 'subtitle'].forEach(kind => {
          const data = deep[kind === 'audio' ? 'audioChartData' : 'subtitleChartData'] || [];
          if (data.some(item => item.value > 0)) ChartHelper.renderDoughnut(`chart-deep-${kind}`, data.map(item => item.name === 'None' ? I18n.t('common.none') : item.name), data.map(item => item.value), { onClick: index => Router.navigate(historyURL(`hideZapped=true&${kind}=${encodeURIComponent(data[index].name)}`)) });
          else ChartHelper.showEmpty(`chart-deep-${kind}`, I18n.t(kind === 'audio' ? 'deepInsights.noAudioData' : 'deepInsights.noSubtitleData'));
        });
        const deepKeys = { 'chart-stream-methods': ['streamMethods', 'streamMethodsDesc'], 'chart-resolution-matrix': ['resolutionMatrix', 'resolutionMatrixDesc'], 'chart-device-ecosystem': ['deviceEcosystem', 'deviceEcosystemDesc'] };
        Object.entries(deepKeys).forEach(([id, keys]) => { const card = deepContainer.querySelector(`#${id}`)?.closest('.chart-card'); keys.forEach((key, index) => { const target = card?.querySelector(index ? '.card-subtitle' : '.card-title'); if (target) target.textContent = I18n.t(`deepInsights.${key}`) || target.textContent; }); });

        // Stream methods chart
        const streamMethods = deep.streamMethodsChartData || [];
        if (streamMethods.length > 0 && streamMethods.some(s => (s.value || 0) > 0)) {
          const labels = streamMethods.map(s => s.name || '?');
          const values = streamMethods.map(s => Number(s.value || 0));
          ChartHelper.renderDoughnut('chart-stream-methods', labels, values, {
            colors: ['#10b981', '#f59e0b', '#3b82f6', '#a855f7'],
            isHours: false,
          });
        } else {
          ChartHelper.showEmpty('chart-stream-methods', I18n.t('ui.noStreamingMethod'));
        }

        // Resolution matrix chart
        const resolutions = deep.resolutionChartData || [];
        if (resolutions.length > 0 && resolutions.some(r => (r.value || 0) > 0)) {
          const labels = resolutions.map(r => r.name === 'Unknown' ? (I18n.t('deepInsights.missingResolution') || 'Résolution non renseignée') : r.name || '?');
          const values = resolutions.map(r => Number(r.value || 0));
          ChartHelper.renderDoughnut('chart-resolution-matrix', labels, values, { isHours: false, onClick: index => Router.navigate(historyURL(`hideZapped=true&resolution=${encodeURIComponent(resolutions[index].name)}`)) });
        } else {
          ChartHelper.showEmpty('chart-resolution-matrix', I18n.t('ui.noRecordedResolution'));
        }

        // Device ecosystem chart
        const devices = deep.applicationChartData || (deep.topClients || []).map(client => ({ name: client.clientName, value: client.count, client: client.clientName }));
        if (devices.length > 0 && devices.some(d => (d.value || 0) > 0)) {
          const labels = devices.map(d => d.name || '?');
          const values = devices.map(d => Number(d.value || 0));
          ChartHelper.renderDoughnut('chart-device-ecosystem', labels, values, { isHours: false, onClick: index => Router.navigate(historyURL(`hideZapped=true&client=${encodeURIComponent(devices[index].client)}${devices[index].device ? '&device='+encodeURIComponent(devices[index].device) : ''}`)) });
        } else {
          ChartHelper.showEmpty('chart-device-ecosystem', I18n.t('ui.noRecordedDevice'));
        }
      }
    } catch (e) {
      if (!pageSignal.aborted && requestNumber === latestRequest) {
        document.getElementById('dash-granular-container').innerHTML = `<div class="empty-state">${Utils.escapeHtml(e.message)}</div>`;
        Toast.error(e.message);
      }
    }
  };
}
