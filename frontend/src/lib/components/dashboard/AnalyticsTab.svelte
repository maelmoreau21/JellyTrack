<script lang="ts">
  import DeepInsights from './DeepInsights.svelte';
  import GranularStats from './GranularStats.svelte';
  import Habits from './Habits.svelte';
  import PeakHours from './PeakHours.svelte';
  import { useDashboard } from './context';
  import type { DashboardData, DeepData, GranularData, PredictionsData } from './types';

  let { data, peaks }: { data: DashboardData | undefined; peaks: NonNullable<PredictionsData['peakPredictions']> } = $props();

  const { app, view } = useDashboard();
  const { API, Toast } = app;
  const signal = app.State.pageController.signal;

  let result = $state.raw<{ granular: GranularData; deep: DeepData }>();
  let failure = $state<string>();
  let latestRequest = 0;

  export async function load(): Promise<void> {
    const request = ++latestRequest;
    const outdated = () => signal.aborted || request !== latestRequest;
    try {
      const params = view.filterParams();
      const [granular, deep] = await Promise.all([
        API.getJSON<GranularData>(`/api/stats/granular?${params}`),
        API.getJSON<DeepData>(`/api/stats/deep?${params}`),
      ]);
      if (outdated()) return;
      result = { granular, deep };
      failure = undefined;
    } catch (error) {
      if (outdated()) return;
      failure = (error as Error).message;
      Toast.error(failure);
    }
  }
</script>

<!-- Charts need a visible tab to be measured. -->
{#if view.tab === 'analytics'}
  <div class="u-flex u-col u-gap-1_5 u-mb-1_5">
    {#key data}
      {#if data}<Habits {data} />{/if}
    {/key}
    {#if peaks.length}<PeakHours predicted={peaks} />{/if}
  </div>
{/if}
<div class="u-mb-1_5" id="dash-deep-insights-container">
  {#key result}
    {#if result}<DeepInsights data={result.deep} />{/if}
  {/key}
</div>
<div class="u-flex u-col u-gap-1_5" id="dash-granular-container">
  {#if failure !== undefined}
    <div class="empty-state">{failure}</div>
  {:else}
    {#key result}
      {#if result}<GranularStats data={result.granular} deep={result.deep} />{/if}
    {/key}
  {/if}
</div>
