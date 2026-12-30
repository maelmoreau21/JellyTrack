<script lang="ts">
  // Pauses, seeks and other counters, session after session.
  import { series } from '../../runtime/palette';
  import Chart from '../Chart.svelte';
  import Section from './Section.svelte';
  import { createChart, type ChartHelper } from './charts';
  import type { TelemetryField } from './detail';
  import type { MediaServices } from './services';

  let { s, rows, fields, music }: { s: MediaServices; rows: Record<string, unknown>[]; fields: TelemetryField[]; music: boolean } = $props();

  function draw(charts: ChartHelper, id: string) {
    const used = fields.filter(({ field }) => rows.some(row => Number(row[field]) > 0));
    createChart(charts, id, {
      type: 'line',
      data: {
        labels: rows.map(row => s.date(row.startedAt as string)),
        datasets: used.map(({ field, title }, index) => ({
          label: s.t(title),
          data: rows.map(row => Number(row[field] || 0)),
          borderColor: series(index),
          pointBackgroundColor: series(index),
          tension: 0.15,
          pointRadius: 3,
        })),
      },
      options: { responsive: true, maintainAspectRatio: false, scales: { y: { beginAtZero: true, ticks: { precision: 0 } } } },
    });
  }
</script>

<Section {s} title="mediaProfile.telemetryTimeline" description={s.t(music ? 'mediaProfile.telemetryTimelineMusicDesc' : 'mediaProfile.telemetryTimelineVideoDesc')}>
  <div class="mr-chart"><Chart app={s.app} id="mr-counters" {draw} /></div>
</Section>
