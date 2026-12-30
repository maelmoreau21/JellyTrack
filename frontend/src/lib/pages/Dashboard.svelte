<script lang="ts">
  // Dashboard: filters, live widgets, overview, detailed analysis and network tabs.
  import { onDestroy, onMount, untrack } from 'svelte';
  import AnalyticsTab from '../components/dashboard/AnalyticsTab.svelte';
  import DashboardHeader from '../components/dashboard/DashboardHeader.svelte';
  import HealthBar from '../components/dashboard/HealthBar.svelte';
  import NetworkTab from '../components/dashboard/NetworkTab.svelte';
  import Overview from '../components/dashboard/Overview.svelte';
  import StreamDialogs from '../components/dashboard/StreamDialogs.svelte';
  import TodayBanner from '../components/dashboard/TodayBanner.svelte';
  import Trending from '../components/dashboard/Trending.svelte';
  import { setDashboard, type Translate } from '../components/dashboard/context';
  import { LiveFeed } from '../components/dashboard/live-feed.svelte';
  import type { DashboardData, PredictionsData, ServerOption } from '../components/dashboard/types';
  import { DashboardView, type Tab } from '../components/dashboard/view.svelte';
  import type { App } from '../runtime/app';

  let { app }: { app: App } = $props();

  const { State, I18n, API, Toast } = untrack(() => app);
  const signal = State.pageController.signal;
  const t: Translate = (key, params) => String(I18n.t(key, params));
  const view = new DashboardView(window.location.search);
  const feed = untrack(() => new LiveFeed(app, view));
  untrack(() => setDashboard({ app, t, view, feed }));

  const tabs: { id: Tab; label: string }[] = [
    { id: 'overview', label: t('dashboard.overviewTab') },
    { id: 'analytics', label: t('dashboard.detailedTab') },
    { id: 'network', label: t('dashboard.networkTab') },
  ];

  let data = $state.raw<DashboardData>();
  let servers = $state.raw<ServerOption[]>([]);
  let latestRequest = 0;
  let predictions = $state.raw<PredictionsData>({});
  let analytics: AnalyticsTab;
  let network: NetworkTab;
  let dialogs: StreamDialogs;

  async function loadOverview() {
    const request = ++latestRequest;
    try {
      const answer = await API.getJSON<DashboardData>(view.dashboardURL());
      if (request !== latestRequest || signal.aborted) return;
      data = answer;
      void loadPredictions();
    } catch (error) {
      if (!signal.aborted) Toast.error((error as Error).message || t('ui.loadingFailed'));
    }
  }

  async function loadPredictions() {
    try {
      const answer = await API.getJSON<PredictionsData>('/api/predictions');
      if (!signal.aborted) predictions = answer;
    } catch { /* These blocks are optional. */ }
  }

  // The optional filter must not delay the dashboard data.
  async function loadServers() {
    if (!State.navigation.multiServer) return;
    try {
      const answer = await API.getJSON<{ servers?: ServerOption[] }>('/api/settings/jellyfin-servers');
      if (!signal.aborted) servers = answer.servers || [];
    } catch { /* The page works without this filter. */ }
  }

  function loadTab() {
    if (view.tab === 'analytics') void analytics.load();
    if (view.tab === 'network') void network.load();
  }

  async function applyFilters() {
    await window.JellyTrackUI.history(`${window.location.pathname}?${view.filterParams()}`, true);
    if (signal.aborted) return;
    void loadOverview();
    loadTab();
  }

  function selectTab(tab: Tab) {
    view.tab = tab;
    if (tab === 'overview') view.redraws++;
    else loadTab();
  }

  function refresh() {
    void feed.loadHealth();
    void feed.loadStreams();
    void applyFilters();
    Toast.info(t('ui.dataRefreshed'));
  }

  onMount(async () => {
    await Promise.all([loadServers(), feed.loadHealth(), feed.loadStreams(), loadOverview()]);
    if (!signal.aborted) feed.open();
  });
  onDestroy(() => feed.close());
</script>

<DashboardHeader {servers} {data} onfilter={applyFilters} onrefresh={refresh} />

<div class="dashboard-tablist tabs" id="dashboard-tablist">
  {#each tabs as { id, label } (id)}
    <button class={['dash-tab-btn', { active: view.tab === id }]} data-tab={id} onclick={() => selectTab(id)}>{label}</button>
  {/each}
</div>

<div id="tab-content-overview" class={{ hidden: view.tab !== 'overview' }}>
  <TodayBanner {data} />
  <Overview {data} onmessage={stream => dialogs.askMessage(stream)} onstop={stream => dialogs.askStop(stream)} />
  {#if predictions.trendingMedia?.length}
    <div class="u-mt-1_5"><Trending media={predictions.trendingMedia} /></div>
  {/if}
</div>
<div id="tab-content-analytics" class={{ hidden: view.tab !== 'analytics' }}>
  <AnalyticsTab bind:this={analytics} {data} peaks={predictions.peakPredictions || []} />
</div>
<div id="tab-content-network" class={{ hidden: view.tab !== 'network' }}>
  <NetworkTab bind:this={network} />
</div>

<footer id="dash-system-health-container">
  {#if feed.health}<HealthBar health={feed.health} />{/if}
</footer>

<StreamDialogs bind:this={dialogs} />
