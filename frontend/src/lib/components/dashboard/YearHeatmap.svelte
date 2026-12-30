<script lang="ts">
  import { useDashboard } from './context';
  import { yearCalendar, type CalendarCell } from './heatmap';
  import type { DashboardData, DetailSession } from './types';
  import { TOTAL_LIBRARY } from './view.svelte';

  let { data }: { data: DashboardData } = $props();

  const { app, t, view } = useDashboard();
  const { API, I18n, Modal, Router, Utils } = app;
  const months = Utils.months();
  const [sunday, ...weekdays] = Utils.weekdays('narrow');
  const dayNames = [...weekdays, sunday];
  const libraryKeys: Record<string, string> = { Movie: 'movies', Series: 'series', Audio: 'music', Book: 'books' };

  const libraries = $derived([TOTAL_LIBRARY, ...(data.yearlyHeatmap?.libraryTypes || [])]);
  const days = $derived.by(() => {
    const byType = data.yearlyHeatmap?.dataByType || data.yearlyHeatmap?.heatmapDataByType || {};
    return byType[view.heatmapLibrary] || byType[TOTAL_LIBRARY] || [];
  });
  const calendar = $derived(data.yearlyHeatmap && yearCalendar(days, view.heatmapYear));

  let sessions = $state.raw<DetailSession[]>([]);

  function libraryLabel(type: string): string {
    if (type === TOTAL_LIBRARY) return t('common.all');
    return t(`common.${libraryKeys[type] || type}`) || type;
  }

  /** A day without a time, read in the local time zone. */
  const dayName = (date: string) => Utils.formatDate(`${date}T00:00:00`);

  async function showDay({ date, count }: CalendarCell) {
    if (!count) return;
    try {
      const detail = await API.getJSON<{ sessions?: DetailSession[] }>(view.calendarURL(date));
      sessions = detail.sessions || [];
      Modal.showAction({
        title: `${dayName(date)} · ${I18n.tn('count.plays', count)}`,
        body: dayBody,
        cancelText: t('ui.close'),
        confirmText: t('ui.viewFullLogs'),
        onConfirm: () => Router.navigate(view.historyURL({ dateFrom: date, dateTo: date })),
      });
    } catch { /* The calendar stays usable without the details. */ }
  }

  function openWithKeyboard(event: KeyboardEvent, cell: CalendarCell) {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    void showDay(cell);
  }
</script>

{#snippet dayBody()}
  {#if sessions.length}
    <div class="ranking-list u-maxh-360px u-overflow-y-auto">
      {#each sessions as session, index (index)}
        <div class="ranking-item">
          <span class="ranking-badge">▶</span>
          <div class="ranking-name">
            <b>{session.username}</b> — {session.mediaTitle}
            <div class="text-xs text-muted-foreground">{Utils.formatSeconds((session.durationMin || 0) * 60)} • {session.clientName || t('ui.unknown')}</div>
          </div>
        </div>
      {/each}
    </div>
  {:else}
    <p class="text-muted-foreground">{t('ui.noDetailsForThisDate')}</p>
  {/if}
{/snippet}

<div class="card">
  <div class="card-header">
    <div class="card-title-group u-flex u-row u-justify-space-between u-items-center u-w-100pct u-wrap-wrap u-gap-0_5">
      <div>
        <div class="card-title">{t('charts.yearlyActivity')}</div>
        <div class="card-subtitle" id="dash-heatmap-summary">{calendar ? I18n.tn('count.playsInYear', calendar.total, { year: view.heatmapYear }) : t('ui.sessionsRecordedOverTheYear')}</div>
      </div>
      <div class="u-flex u-items-center u-gap-0_5">
        <button class="btn btn-secondary btn-sm" id="btn-heatmap-prev-year" onclick={() => view.heatmapYear--}>◀</button>
        <span class="app-chip font-bold u-minw-60px u-text-center" id="heatmap-current-year">{view.heatmapYear}</span>
        <button class="btn btn-secondary btn-sm" id="btn-heatmap-next-year" onclick={() => view.heatmapYear++}>▶</button>
      </div>
    </div>
    <div class="u-flex u-gap-0_4 u-mt-0_6 u-wrap-wrap" id="dash-heatmap-lib-filters">
      {#each libraries as type, index (index)}
        <button class={['time-pill-btn', { active: view.heatmapLibrary === type }]} data-lib={type} onclick={() => { view.heatmapLibrary = type || TOTAL_LIBRARY; }}>{libraryLabel(type)}</button>
      {/each}
    </div>
  </div>
  <div class="yearly-heatmap-wrapper u-p-1" id="dash-heatmap-grid-container">
    {#if calendar}
      <table class="activity-calendar-table">
        <thead>
          <tr>
            <th class="u-w-18px"></th>
            {#each calendar.months as { month, span }, index (index)}
              {#if month === null}
                <th></th>
              {:else}
                <th class="u-fs-0_65 u-muted u-text-left u-fw-600 u-pb-3px" colspan={span}>{months[month]}</th>
              {/if}
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each calendar.rows as row, weekday (weekday)}
            <tr>
              <td class="u-fs-0_68 u-muted u-pr-6px u-fw-600">{dayNames[weekday]}</td>
              {#each row as cell, week (week)}
                <td>
                  <div
                    class={['activity-calendar-cell', `cal-lvl-${cell.level}`, { 'u-opacity-0_2': !cell.inYear }]}
                    role="button"
                    tabindex="0"
                    title="{dayName(cell.date)} · {I18n.tn('count.plays', cell.count)}"
                    data-date={cell.date}
                    data-count={cell.count}
                    onclick={() => showDay(cell)}
                    onkeydown={event => openWithKeyboard(event, cell)}
                  ></div>
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
      <div class="heatmap-legend">
        <span>{t('charts.less')}</span>
        {#each [0, 1, 2, 3, 4] as level (level)}
          <span class="activity-calendar-cell cal-lvl-{level} u-inline-block"></span>
        {/each}
        <span>{t('charts.more')}</span>
      </div>
    {:else}
      <div class="skeleton u-h-140px"></div>
    {/if}
  </div>
</div>
