<script lang="ts">
  // Dashboard: filters, live widgets, overview, detailed analysis and network tabs.
  import { onDestroy, onMount, untrack } from 'svelte';
  import AnalyticsTab from '../components/dashboard/AnalyticsTab.svelte';
  import DashboardHeader from '../components/dashboard/DashboardHeader.svelte';
  import HealthBar from '../components/dashboard/HealthBar.svelte';
  import NetworkTab from '../components/dashboard/NetworkTab.svelte';
  import Overview from '../components/dashboard/Overview.svelte';
  import Predictions from '../components/dashboard/Predictions.svelte';
  import StreamDialogs from '../components/dashboard/StreamDialogs.svelte';
  import TodayBanner from '../components/dashboard/TodayBanner.svelte';
  import { setDashboard, type Translate } from '../components/dashboard/context';
  import { LiveFeed } from '../components/dashboard/live-feed.svelte';
  import type { DashboardData, ServerOption } from '../components/dashboard/types';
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
  let predictions: Predictions;
  let analytics: AnalyticsTab;
  let network: NetworkTab;
  let dialogs: StreamDialogs;

  async function loadOverview() {
    const request = ++latestRequest;
    try {
      const answer = await API.getJSON<DashboardData>(view.dashboardURL());
      if (request !== latestRequest || signal.aborted) return;
      data = answer;
      void predictions.load();
    } catch (error) {
      if (!signal.aborted) Toast.error((error as Error).message || t('ui.loadingFailed'));
    }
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

  // Nothing displays the hardware any more, but the page still asks for it as before.
  const loadHardware = () => API.getJSON('/api/hardware').catch(() => undefined);

  function refresh() {
    void feed.loadHealth();
    void loadHardware();
    void feed.loadStreams();
    void applyFilters();
    Toast.info(t('ui.dataRefreshed'));
  }

  onMount(async () => {
    await Promise.all([loadServers(), feed.loadHealth(), loadHardware(), feed.loadStreams(), loadOverview()]);
    if (!signal.aborted) feed.open();
  });
  onDestroy(() => feed.close());
</script>

<DashboardHeader {servers} {data} onfilter={applyFilters} onrefresh={refresh} />

<div id="dash-system-health-container">
  {#if feed.health}<HealthBar health={feed.health} />{/if}
</div>

<TodayBanner {data} />

<div class="dashboard-tablist" id="dashboard-tablist">
  {#each tabs as { id, label } (id)}
    <button class={['dash-tab-btn', { active: view.tab === id }]} data-tab={id} onclick={() => selectTab(id)}>{label}</button>
  {/each}
</div>

<div id="tab-content-overview" class={{ hidden: view.tab !== 'overview' }}>
  <Overview {data} onmessage={stream => dialogs.askMessage(stream)} onstop={stream => dialogs.askStop(stream)} />
  <Predictions bind:this={predictions} />
</div>
<div id="tab-content-analytics" class={{ hidden: view.tab !== 'analytics' }}>
  <AnalyticsTab bind:this={analytics} />
</div>
<div id="tab-content-network" class={{ hidden: view.tab !== 'network' }}>
  <NetworkTab bind:this={network} />
</div>

<StreamDialogs bind:this={dialogs} />
