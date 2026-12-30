// Charts of the overview tab, from the answer of /api/dashboard.
import type { App } from '../../runtime/app';
import type { DashboardContext } from './context';
import type { DashboardData, NamedValue, TrendPoint } from './types';

export type Draw = (charts: App['ChartHelper'], id: string) => void;

const BLUE = '#38bdf8';
const GREEN = '#22c55e';
const AMBER = '#f59e0b';
const VIOLET = '#a855f7';
const GREY = '#94a3b8';
const PEAK = '#f97316';

const hasValue = (rows?: NamedValue[]): rows is NamedValue[] => Boolean(rows?.some(row => (row.value || 0) > 0));

/** One colour for every bar, another for the highest. */
function highlightPeak(values: number[], color: string, peak: string): string[] {
  const highest = Math.max(...values, 0);
  return values.map(value => value === highest && highest > 0 ? peak : color);
}

export function overviewCharts({ app, t, view }: DashboardContext, data: DashboardData) {
  const { Utils, Router } = app;
  const trend = data.trendData || [];
  const series = (key: keyof TrendPoint) => trend.map(point => Number(point[key]) || 0);
  const openHistory = (filter: Record<string, string>) => void Router.navigate(view.historyURL(filter));

  // The charts are drawn again when the tab comes back.
  const chart = (draw: Draw): Draw => (charts, id) => {
    void view.redraws;
    draw(charts, id);
  };

  const volumes = chart((charts, id) => {
    if (!trend.length) return charts.showEmpty(id, t('ui.noTrendAvailable'));
    charts.renderMultiLine(id, trend.map(point => point.time), [
      { label: t('charts.movies'), data: series('movieVolume'), color: BLUE },
      { label: t('charts.series'), data: series('seriesVolume'), color: GREEN },
      { label: t('charts.music'), data: series('musicVolume'), color: AMBER },
      { label: t('charts.books'), data: series('booksVolume'), color: VIOLET },
    ], { isHours: true });
  });

  const categories = chart((charts, id) => {
    const rows = data.categoryPieData;
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noPlaysInThisPeriod'));
    const kinds: Record<string, { label: string; type: string }> = {
      movies: { label: t('media.movies'), type: 'Movie' },
      series: { label: t('media.series'), type: 'Episode' },
      music: { label: t('media.music'), type: 'Audio' },
      books: { label: t('media.books'), type: 'AudioBook' },
    };
    Object.assign(kinds, { Movie: kinds.movies, Series: kinds.series, Audio: kinds.music, Book: kinds.books });
    charts.renderDoughnut(id, rows.map(row => kinds[row.name]?.label || row.name), rows.map(row => row.value), {
      isHours: true,
      colors: [BLUE, GREEN, AMBER, VIOLET],
      onClick: (index: number) => openHistory({ type: kinds[rows[index]?.name ?? '']?.type || 'Movie' }),
    });
  });

  const libraryPlays = chart((charts, id) => {
    if (!trend.length) return charts.showEmpty(id, t('ui.noRecordedPlays'));
    charts.renderMultiLine(id, trend.map(point => point.time), [
      { label: t('charts.movies'), data: series('moviePlays'), color: '#3b82f6' },
      { label: t('charts.series'), data: series('seriesPlays'), color: GREEN },
      { label: t('charts.music'), data: series('musicPlays'), color: '#eab308' },
      { label: t('charts.books'), data: series('booksPlays'), color: VIOLET },
      { label: t('ui.totalPlays'), data: series('totalViews'), color: GREY },
    ], { isHours: false });
  });

  const platforms = chart((charts, id) => {
    const rows = data.platformChartData;
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noPlatformDetected'));
    charts.renderDoughnut(id, rows.map(row => row.name === '?' ? t('common.unknown') : row.name), rows.map(row => row.value), {
      isHours: false,
      onClick: (index: number) => openHistory({ client: rows[index]!.name }),
    });
  });

  const hours = (onHour: (hour: string, count: number, average: number) => void) => chart((charts, id) => {
    const rows = data.hourlyChartData || [];
    if (!rows.length) return charts.showEmpty(id, t('ui.noHourlyActivity'));
    const values = rows.map(row => Number(row.count || row.value || 0));
    const known = values.filter(Number.isFinite);
    const average = known.length ? Math.round(known.reduce((sum, value) => sum + value, 0) / known.length) : 0;
    charts.renderBar(id, rows.map(row => row.hour), values, {
      backgroundColors: highlightPeak(values, BLUE, PEAK),
      label: t('playback.plays'),
      onClick: (_index: number, hour: string, count: number) => onHour(hour, count, average),
    });
  });

  const weekdays = chart((charts, id) => {
    const [sunday, ...days] = Utils.weekdays();
    // The API names the days in French.
    const counts = new Map((data.dayOfWeekChartData || []).map(row => [(row.day || '').trim().slice(0, 3), Number(row.count || 0)]));
    const values = ['Lun', 'Mar', 'Mer', 'Jeu', 'Ven', 'Sam', 'Dim'].map(day => counts.get(day) || 0);
    charts.renderBar(id, [...days, sunday], values, {
      backgroundColors: highlightPeak(values, '#059669', '#ea580c'),
      label: t('playback.plays'),
    });
  });

  const months = chart((charts, id) => {
    const year = view.monthlyYear;
    const hoursByMonth = new Map((data.monthlyWatchData || []).map(row => [row.month, row.hours]));
    const values = Array.from({ length: 12 }, (_, month) => hoursByMonth.get(`${year}_${month}`) || 0);
    charts.renderBar(id, Utils.months(), values, {
      backgroundColors: highlightPeak(values, BLUE, PEAK),
      isHours: true,
      onClick: (month: number) => openHistory({
        dateFrom: `${year}-${String(month + 1).padStart(2, '0')}-01`,
        dateTo: new Date(Date.UTC(year, month + 1, 0)).toISOString().slice(0, 10),
      }),
    });
  });

  const completion = chart((charts, id) => {
    const rows = data.completionData;
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noCompletionData'));
    const kinds: Record<string, { label: string; color: string }> = {
      completed: { label: t('dashboard.completed'), color: GREEN },
      partial: { label: t('dashboard.partial'), color: AMBER },
      abandoned: { label: t('dashboard.abandoned'), color: '#ef4444' },
    };
    charts.renderDoughnut(id, rows.map(row => kinds[row.name]?.label || row.name), rows.map(row => row.value), {
      colors: rows.map(row => kinds[row.name]?.color || GREY),
      isHours: false,
    });
  });

  const clientFamilies = chart((charts, id) => {
    const rows = data.clientCategoryData || [];
    if (!rows.some(row => (row.count || 0) > 0)) return charts.showEmpty(id, t('ui.noDeviceType'));
    const colors: Record<string, string> = { TV: '#6366f1', Web: '#3b82f6', Mobile: GREEN, Desktop: AMBER };
    const names: Record<string, string> = { Web: t('dashboard.deviceWeb'), Mobile: t('dashboard.deviceMobile'), Desktop: t('dashboard.deviceDesktop'), Autre: t('ui.other') };
    charts.renderHorizontalBar(id, rows.map(row => names[row.category] || row.category), rows.map(row => row.count), {
      backgroundColors: rows.map(row => colors[row.category] || '#71717a'),
      label: t('playback.plays'),
    });
  });

  const serverLoad = chart((charts, id) => {
    const rows = data.serverLoadData || [];
    if (!rows.length) return charts.showEmpty(id, t('ui.noSimultaneousPeak'));
    charts.renderMultiLine(id, rows.map(row => row.time), [
      { label: t('ui.maxSimultaneousStreams'), data: rows.map(row => row.peakStreams || 0), color: '#ec4899', fill: true },
    ], { isHours: false });
  });

  return { volumes, categories, libraryPlays, platforms, hours, weekdays, months, completion, clientFamilies, serverLoad };
}
