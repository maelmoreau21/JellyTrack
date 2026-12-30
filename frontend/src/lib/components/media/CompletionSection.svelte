<script lang="ts">
  // How far viewers go, with the intro and credits markers of the provider.
  import { untrack } from 'svelte';
  import Chart from '../Chart.svelte';
  import Section from './Section.svelte';
  import type { ChartHelper } from './charts';
  import { completionRows, visibleMarkers } from './detail';
  import type { MediaServices } from './services';
  import type { Marker, MediaDetail } from './types';

  let { s, item, markers }: { s: MediaServices; item: MediaDetail; markers?: Marker[] | null } = $props();

  const shown = $derived(visibleMarkers(markers, item.durationMs));
  const rows = untrack(() => completionRows(item));

  function draw(charts: ChartHelper, id: string) {
    if (rows.some(row => row.count > 0)) {
      charts.renderBar(id, rows.map(row => row.label), rows.map(row => row.count), { label: s.t('mediaProfile.colSessions') });
    } else {
      charts.showEmpty(id, s.t('common.noData', {}, s.t('noResults')));
    }
  }

  function position(marker: Marker) {
    return `${s.decimal(Number(marker.positionMs) / Number(item.durationMs) * 100)}%`;
  }
</script>

<Section {s} title="mediaProfile.completionDist" description={s.t('mediaProfile.completionDistDesc')}>
  <div class="mr-chart mr-dropoff-chart"><Chart app={s.app} id="mr-completion" {draw} /></div>
  {#if shown.length}
    <div class="mr-completion-markers">
      {#each shown as marker}
        <span title={s.ms(marker.positionMs)}>{s.t(`mediaProfile.${marker.key}`)} · {position(marker)}</span>
      {/each}
    </div>
  {/if}
</Section>
