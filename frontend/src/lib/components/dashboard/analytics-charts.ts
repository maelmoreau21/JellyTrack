// Charts of the detailed tab, from the answers of /api/stats/granular and /api/stats/deep.
import { series as colour, token } from '../../runtime/palette';
import { playMethod } from '../playback/method';
import type { DashboardContext } from './context';
import type { Draw } from './overview-charts';
import type { DailyRow, DeepData, GranularData, NamedValue } from './types';

const SEGMENTS = [
  { name: 'skipped', tint: () => colour(7) },
  { name: 'abandoned', tint: () => colour(1) },
  { name: 'almost', tint: () => colour(3) },
  { name: 'finished', tint: () => colour(0) },
];

const hasValue = (rows: { value?: number }[]) => rows.some(row => (row.value || 0) > 0);
const numbers = (rows: { value?: number }[]) => rows.map(row => Number(row.value || 0));
const oneDay = (row?: DailyRow) => ({ dateFrom: String(row?.time), dateTo: String(row?.time) });

function historyOpener({ app, view }: DashboardContext) {
  return (filter: Record<string, string>) => void app.Router.navigate(view.historyURL(filter));
}

export function granularCharts(context: DashboardContext, data: GranularData, deep: DeepData) {
  const { t } = context;
  const openHistory = historyOpener(context);
  const daily = data.dailyData || [];
  const hourly = data.hourlyData || [];
  const libraries = data.collections || [];
  const libraryName = (name: string) => name === 'Unknown' ? t('granular.unassignedLibrary') : name;

  const playsPerDay: Draw = (charts, id) => {
    if (!daily.length) return charts.showEmpty(id, t('ui.noDailyPlays'));
    charts.renderBar(id, daily.map(row => row.time), daily.map(row => Number(row.totalPlays || 0)), {
      label: t('granular.playsPerDay'),
      onClick: (index: number) => openHistory(oneDay(daily[index])),
    });
  };

  const durationPerDay: Draw = (charts, id) => {
    if (!daily.length) return charts.showEmpty(id, t('ui.noRecordedDuration'));
    charts.renderArea(id, daily.map(row => row.time), daily.map(row => Number(row.totalDuration || 0)), {
      label: t('granular.durationPerDay'),
      isHours: true,
      onClick: (index: number) => openHistory(oneDay(daily[index])),
    });
  };

  const byLibrary = (measure: 'plays' | 'duration'): Draw => (charts, id) => {
    if (!daily.length || !libraries.length) return charts.showEmpty(id, t('ui.noDataByLibrary'));
    const series = libraries.map((library, index) => ({
      label: libraryName(library),
      data: daily.map(row => Number(row[`${library}_${measure}`] || 0)),
      color: colour(index),
    }));
    charts.renderStackedBar(id, daily.map(row => row.time), series, {
      isHours: measure === 'duration',
      onClick: (index: number, _day: string, library: number) => openHistory({ library: String(libraries[library]), ...oneDay(daily[index]) }),
    });
  };

  const durationByHour: Draw = (charts, id) => {
    if (!hourly.length) return charts.showEmpty(id, t('ui.noHourlyData'));
    charts.renderArea(id, hourly.map(row => row.time), hourly.map(row => Number(row.duration || 0)), { label: t('ui.totalTimeH'), isHours: true });
  };

  const completionByLibrary: Draw = (charts, id) => {
    const rows = data.dropOffData || [];
    if (!rows.length) return charts.showEmpty(id, t('ui.noCompletionData'));
    charts.renderHorizontalBar(id, rows.map(row => libraryName(row.time) || t('granular.unassignedLibrary')), rows.map(row => Number(row.completion || 0)), {
      label: t('granular.completionPct'),
      onClick: (index: number) => openHistory({ library: String(rows[index]?.time) }),
    });
  };

  const abandonment: Draw = (charts, id) => {
    const counts = new Map((data.dropSegments || []).map(row => [row.name, Number(row.value || 0)]));
    const values = SEGMENTS.map(segment => counts.get(segment.name) || 0);
    if (!values.some(value => value > 0)) return charts.showEmpty(id, t('common.noData'));
    charts.renderDoughnut(id, SEGMENTS.map(segment => t(`granular.${segment.name}`)), values, {
      colors: SEGMENTS.map(segment => segment.tint()),
      onClick: (index: number) => openHistory({ completion: SEGMENTS[index]?.name ?? '' }),
    });
  };

  const tracks = (kind: 'audio' | 'subtitle', rows: NamedValue[], missing: string, empty: string): Draw => (charts, id) => {
    if (!hasValue(rows)) return charts.showEmpty(id, empty);
    charts.renderDoughnut(id, rows.map(row => row.name || missing), numbers(rows), {
      isHours: false,
      onClick: (index: number) => openHistory({ [kind]: String(rows[index]?.name) }),
    });
  };

  return {
    playsPerDay,
    durationPerDay,
    playsByLibrary: byLibrary('plays'),
    durationByLibrary: byLibrary('duration'),
    durationByHour,
    completionByLibrary,
    abandonment,
    audio: tracks('audio', data.audioData || deep.audioChartData || [], t('common.unknown'), t('ui.noRecordedAudioTrack')),
    subtitles: tracks('subtitle', data.subtitleData || deep.subtitleChartData || [], t('ui.off'), t('ui.noSubtitlesUsed')),
  };
}

export function deepCharts(context: DashboardContext, data: DeepData) {
  const { t } = context;
  const openHistory = historyOpener(context);

  const tracks = (kind: 'audio' | 'subtitle', rows: NamedValue[], empty: string): Draw => (charts, id) => {
    if (!hasValue(rows)) return charts.showEmpty(id, empty);
    charts.renderDoughnut(id, rows.map(row => row.name === 'None' ? t('common.none') : row.name), rows.map(row => row.value), {
      onClick: (index: number) => openHistory({ hideZapped: 'true', [kind]: String(rows[index]?.name) }),
    });
  };

  const streamMethods: Draw = (charts, id) => {
    const rows = data.streamMethodsChartData || [];
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noStreamingMethod'));
    const methods = rows.map(row => playMethod(t, row.name));
    charts.renderDoughnut(id, methods.map(method => method.label), numbers(rows), {
      colors: methods.map(method => token(method.color)),
      isHours: false,
    });
  };

  const resolutions: Draw = (charts, id) => {
    const rows = data.resolutionChartData || [];
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noRecordedResolution'));
    charts.renderDoughnut(id, rows.map(row => row.name === 'Unknown' ? t('deepInsights.missingResolution') : row.name || '?'), numbers(rows), {
      isHours: false,
      onClick: (index: number) => openHistory({ hideZapped: 'true', resolution: String(rows[index]?.name) }),
    });
  };

  const devices: Draw = (charts, id) => {
    const clients = (data.topClients || []).map(client => ({ name: client.clientName, value: client.count, client: client.clientName, device: '' }));
    const rows = data.applicationChartData || clients;
    if (!hasValue(rows)) return charts.showEmpty(id, t('ui.noRecordedDevice'));
    charts.renderDoughnut(id, rows.map(row => row.name && row.name !== '?' ? row.name : t('common.unknown')), numbers(rows), {
      isHours: false,
      onClick: (index: number) => {
        const { client, device } = rows[index] ?? {};
        openHistory({ hideZapped: 'true', client: String(client), ...(device ? { device } : {}) });
      },
    });
  };

  return {
    streamMethods,
    resolutions,
    devices,
    audio: tracks('audio', data.audioChartData || [], t('deepInsights.noAudioData')),
    subtitles: tracks('subtitle', data.subtitleChartData || [], t('deepInsights.noSubtitleData')),
  };
}
