<script lang="ts">
  import NetworkStats from './NetworkStats.svelte';
  import { useDashboard } from './context';
  import type { GeoData, NetworkData } from './types';

  const { app, view } = useDashboard();
  const { API, Toast } = app;
  const signal = app.State.pageController.signal;

  let result = $state.raw<{ network: NetworkData; geo: GeoData }>();
  let failure = $state<string>();
  let latestRequest = 0;

  export async function load(): Promise<void> {
    const request = ++latestRequest;
    const outdated = () => signal.aborted || request !== latestRequest;
    try {
      const [network, geo] = await Promise.all([
        API.getJSON<NetworkData>(`/api/stats/network?${view.filterParams()}`),
        API.getJSON<GeoData>('/api/geo-stats').catch((error: Error): GeoData => ({ error: error.message })),
      ]);
      if (outdated()) return;
      result = { network, geo };
      failure = undefined;
    } catch (error) {
      if (outdated()) return;
      failure = (error as Error).message;
      Toast.error(failure);
    }
  }
</script>

<div class="u-flex u-col u-gap-1_5" id="dash-network-container">
  {#if failure !== undefined}
    <div class="empty-state">{failure}</div>
  {:else}
    {#key result}
      {#if result}<NetworkStats data={result.network} geo={result.geo} />{/if}
    {/key}
  {/if}
</div>
