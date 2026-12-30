<script lang="ts">
  // Transcoding, most transcoded titles and places of connection.
  import { playMethod } from '../playback/method';
  import CardHeader from './CardHeader.svelte';
  import ChartCard from './ChartCard.svelte';
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { Draw } from './overview-charts';
  import type { GeoData, NetworkData } from './types';

  let { data, geo }: { data: NetworkData; geo: GeoData } = $props();

  const { app, t } = useDashboard();
  const { I18n, Utils } = app;
  const direct = playMethod(t, 'DirectPlay');
  const stream = playMethod(t, 'DirectStream');
  const conversion = playMethod(t, 'Transcode');
  const stats = $derived(data.stats || { totalSessions: 0, directPlaySessions: 0, transcodeSessions: 0, directStreamSessions: 0, transcodePercent: 0, totalTranscodeDuration: 0 });
  const transcoded = $derived(data.coupableTable || []);

  /** The server sends a code, such as `clientCompat`. */
  const cause = (code = '') => t(`network.${code}`) || code || t('common.unknown');

  /** The server sends `?` for an application it does not know. */
  const application = (name?: string) => name && name !== '?' ? name : t('common.unknown');

  type Location = NonNullable<GeoData['locations']>[number];
  function place(location: Location): string {
    if (location.kind === 'local') return t('ui.localNetwork');
    if (location.kind === 'missing') return t('ui.locationNotRecorded');
    return [location.city, location.country].filter(Boolean).join(', ');
  }

  const drawHours: Draw = (charts, id) => {
    const rows = data.hourlyData || [];
    if (!rows.length) return charts.showEmpty(id, t('ui.noHourlyNetworkData'));
    charts.renderStackedArea(id, rows.map(row => row.hour || row.time || row.Hour || row.Time), [
      { label: direct.label, data: rows.map(row => row.DirectPlay ?? (row.directPlay || 0)), color: direct.color },
      { label: conversion.label, data: rows.map(row => row.Transcode ?? (row.transcode || 0)), color: conversion.color },
      { label: stream.label, data: rows.map(row => row.DirectStream ?? (row.directStream || 0)), color: stream.color },
    ]);
  };

  const drawClients: Draw = (charts, id) => {
    const rows = data.clientTranscodeData || [];
    if (!rows.length) return charts.showEmpty(id, t('ui.noClientTranscoding'));
    charts.renderHorizontalBar(id, rows.map(row => application(row.name)), rows.map(row => row.transcodePercent || 0), {
      backgroundColors: conversion.color,
      label: t('ui.transcoded'),
    });
  };
</script>

<div class="stat-grid-4">
  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('network.totalSessions')}</span>
      <Icon name="play" tone="text-blue" />
    </div>
    <div class="stat-num metric-glow-cyan">{stats.totalSessions}</div>
    <div class="stat-desc text-emerald u-fw-600" title={direct.hint}>{direct.label} · {Utils.formatNumber(stats.directPlaySessions)}</div>
  </div>
  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('network.transcodeRate')}</span>
      <Icon name="refresh" tone="text-amber" />
    </div>
    <div class="stat-num metric-glow-amber">{stats.transcodePercent}%</div>
    <div class="stat-desc">{I18n.tn('count.convertedPlays', stats.transcodeSessions)}</div>
  </div>
  <div class="stat-card-modern" title={stream.hint}>
    <div class="stat-header">
      <span class="stat-title">{stream.label}</span>
      <Icon name="screen" tone="text-blue" />
    </div>
    <div class="stat-num metric-glow-blue">{stats.directStreamSessions}</div>
    <div class="stat-desc">{t('network.remuxed')}</div>
  </div>
  <div class="stat-card-modern">
    <div class="stat-header">
      <span class="stat-title">{t('network.transcodeDuration')}</span>
      <Icon name="clock" tone="text-rose" />
    </div>
    <div class="stat-num metric-glow-rose">{Utils.formatHours((stats.totalTranscodeDuration || 0) / 3600)}</div>
    <div class="stat-desc">{t('network.transcodeDurationDesc')}</div>
  </div>
</div>

<div class="dash-grid-2">
  <ChartCard id="chart-net-transcode-hourly" title={t('network.directVsTranscodeByHour')} subtitle={t('network.directVsTranscodeByHourDesc')} height={280} draw={drawHours} />
  <ChartCard id="chart-net-client-transcode" title={t('network.transcodeByClient')} subtitle={t('network.transcodeByClientDesc')} height={280} draw={drawClients} />
</div>

<div class="card">
  <CardHeader title={t('network.mostTranscoded')} subtitle={t('network.mostTranscodedDesc')} />
  <div class="u-p-1 u-overflow-x-auto">
    {#if transcoded.length}
      <table class="table-modern">
        <thead>
          <tr>
            <th>{t('network.colMedia')}</th>
            <th>{t('network.colResolution')}</th>
            <th class="u-text-center">{t('network.colSessions')}</th>
            <th class="u-text-center">{t('network.colDuration')}</th>
            <th>{t('network.colCause')}</th>
            <th>{t('network.colClient')}</th>
          </tr>
        </thead>
        <tbody>
          {#each transcoded as row, index (index)}
            <tr>
              <td>
                <div class="u-flex u-items-center u-gap-0_5">
                  <span class="u-fs-0_75 u-muted">{index + 1}.</span>
                  <span class="u-fw-600" title={row.fullTitle || row.title || ''}>{row.title}</span>
                </div>
              </td>
              <td><span class="badge {row.resolution === '4K' ? 'badge-warning' : 'badge-info'} u-fs-0_7">{row.resolution && row.resolution !== 'Unknown' ? row.resolution : t('common.unknown')}</span></td>
              <td class="metric-glow-amber u-text-center u-fw-700">{row.count}</td>
              <td class="u-text-center u-fs-0_8">{Utils.formatSeconds(row.durationMin * 60)}</td>
              <td><span class="badge badge-danger u-fs-0_72">{cause(row.mainReason)}</span></td>
              <td><span class="u-fs-0_8 u-muted">{application(row.topClient)}</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <div class="text-muted-foreground text-sm u-p-1_5 u-text-center">{t('ui.noTranscodedSessionInThisPeriod')}</div>
    {/if}
  </div>
</div>

<div class="card">
  <CardHeader title="🌍 {t('ui.whereConnectionsComeFrom')}" subtitle={t('ui.locationOfRecordedClientIpAddresses')} />
  <div class="u-p-1">
    <div class="ranking-list">
      {#if geo.error}<p role="status">{geo.error}</p>{/if}
      {#if geo.message}<p role="status">{geo.message}</p>{/if}
      {#each (geo.locations || []).slice(0, 10) as location, index (index)}
        <div class="ranking-item">
          <span class="ranking-badge">🌍</span>
          <span class="ranking-name">{place(location)}</span>
          <span class="ranking-value">{I18n.tn('count.plays', location.sessions)}</span>
        </div>
      {:else}
        <div class="text-muted-foreground text-sm">{t('ui.noGeographicDataRecorded')}</div>
      {/each}
    </div>
  </div>
</div>
