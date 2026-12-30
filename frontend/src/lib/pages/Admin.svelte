<script lang="ts">
  // Administration: server health, media cleanup, plugin diagnostics and server comparison.
  import { flushSync, onMount, untrack } from 'svelte';
  import ActionButton from '../components/admin/ActionButton.svelte';
  import { CleanupView, KINDS, type Kind } from '../components/admin/cleanup.svelte';
  import CleanupPanel from '../components/admin/CleanupPanel.svelte';
  import { createAdmin } from '../components/admin/context';
  import DeleteDialog from '../components/admin/DeleteDialog.svelte';
  import HealthOverview from '../components/admin/HealthOverview.svelte';
  import { glyph } from '../components/admin/icons';
  import LogsPanel from '../components/admin/LogsPanel.svelte';
  import PageHeader from '../components/admin/PageHeader.svelte';
  import { PluginHealth } from '../components/admin/plugin.svelte';
  import PluginPanel from '../components/admin/PluginPanel.svelte';
  import SecurityPanel from '../components/admin/SecurityPanel.svelte';
  import ServerCompare from '../components/admin/ServerCompare.svelte';
  import Tabs from '../components/admin/Tabs.svelte';
  import type { CleanupMedia, CleanupResponse, CompareResponse, HealthResponse } from '../components/admin/types';
  import type { App } from '../runtime/app';

  const HEALTH_TABS = ['cleanup', 'security', 'logs'] as const;
  type HealthTab = typeof HEALTH_TABS[number];
  // Former addresses of the health page.
  const ALIASES = ['log-health', 'plugin-health', 'system-health'];

  let { app, page }: { app: App; page: string } = $props();
  const { State, API, Router } = untrack(() => app);
  const signal = State.pageController.signal;
  // Any address that is not a page of its own shows the health page.
  const view = untrack(() => ['cleanup', 'plugin-diagnostics', 'server-compare'].includes(page) ? page : 'health');
  const redirected = untrack(() => ALIASES.includes(page));

  const admin = createAdmin(untrack(() => app), redraw);
  const { t } = admin;
  const search = new URLSearchParams(location.search);
  const cleanup = new CleanupView(KINDS.find(kind => kind === search.get('cleanupTab')));
  const plugin = new PluginHealth(admin);

  let container = $state<HTMLElement>();
  let revision = $state(0);
  let loading = $state(true);
  let failure = $state('');
  let health = $state.raw<HealthResponse>();
  let comparison = $state.raw<CompareResponse>();
  let tab = $state<HealthTab>(HEALTH_TABS.find(key => key === search.get('tab')) ?? 'cleanup');
  let closures = $state(5);
  let deleting = $state.raw<CleanupMedia[]>();
  let cleanupLoading = false;

  const alerts = $derived(health?.securityAlerts || []);
  const monitorStatus = $derived.by(() => {
    const status = health?.status?.monitor?.status;
    if (status === 'error') return t('dashboard.monitorStatusError');
    if (status === 'ok') return t('dashboard.monitorStatusOk');
    return status === 'running' ? t('dashboard.running') : t('dashboard.idle');
  });

  onMount(() => {
    if (redirected) void Router.navigate('/admin/health', true);
    else void load();
  });

  // Every change builds the content again, as the page always did: open details and the focus
  // start over, except for a focused tab.
  function redraw() {
    if (signal.aborted) return;
    let focusedTab: string | undefined;
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && container?.contains(focused)) {
      focusedTab = focused.dataset.arTab;
      // Removing a focused element forces a layout with both contents, which moves the scroll.
      focused.blur();
    }
    revision++;
    flushSync();
    if (focusedTab) container?.querySelector<HTMLElement>(`[data-ar-tab="${focusedTab}"]`)?.focus();
  }

  async function load() {
    // The first call finds the page already showing its loading message.
    if (!loading) {
      loading = true;
      failure = '';
      redraw();
    }
    try {
      if (view === 'cleanup') cleanup.data = await API.getJSON<CleanupResponse>('/api/admin/cleanup');
      else if (view === 'server-compare') comparison = await API.getJSON<CompareResponse>('/api/admin/server-compare' + compareQuery());
      else if (view === 'plugin-diagnostics') plugin.data = await API.getJSON('/api/admin/plugin/health');
      else {
        health = await API.getJSON<HealthResponse>('/api/admin/health');
        // The health page does not wait for these diagnostics.
        if (tab === 'security') void plugin.load();
        else if (tab === 'cleanup') void loadCleanup();
      }
    } catch (error) {
      if ((error as Error).name !== 'AbortError') failure = (error as Error).message;
    } finally {
      loading = false;
      redraw();
    }
  }

  async function loadCleanup() {
    if (cleanupLoading) return;
    cleanupLoading = true;
    let error = '';
    try {
      cleanup.data = await API.getJSON<CleanupResponse>('/api/admin/cleanup');
    } catch (reason) {
      if ((reason as Error).name !== 'AbortError') error = (reason as Error).message;
    }
    cleanup.error = error;
    cleanupLoading = false;
    redraw();
  }

  /** The address wins over the servers remembered in this browser. */
  function compareQuery() {
    const params = new URLSearchParams(location.search);
    if (params.has('servers')) return location.search;
    try {
      const saved = localStorage.getItem('jellytrack:server-scope');
      if (!saved) return location.search;
      params.set('servers', saved);
      return '?' + params;
    } catch {
      return location.search;
    }
  }

  async function showTab(name: 'health' | 'cleanup', key: string) {
    const params = new URLSearchParams(location.search);
    params.set(name === 'health' ? 'tab' : 'cleanupTab', key);
    await window.JellyTrackUI.history(location.pathname + '?' + params, false);
    redraw();
    container?.querySelector<HTMLElement>(`#ar-${name}-${key}`)?.focus();
  }

  async function selectTab(key: HealthTab) {
    tab = key;
    await showTab('health', key);
    if (key === 'security' && !plugin.data) void plugin.load();
    if (key === 'cleanup' && !cleanup.data) void loadCleanup();
  }

  function selectKind(kind: Kind) {
    cleanup.kind = kind;
    void showTab('cleanup', kind);
  }

  function openDelete() {
    if (cleanup.suggestions.length) deleting = cleanup.suggestions;
  }
</script>

{#snippet cleanupPanel()}
  <CleanupPanel {admin} view={cleanup} onkind={selectKind} ondelete={openDelete} onretry={loadCleanup} />
{/snippet}

{#snippet healthPage(data: HealthResponse)}
  <HealthOverview {admin} health={data} {cleanup} {monitorStatus} />
  <Tabs
    name="health"
    selected={tab}
    onselect={selectTab}
    tabs={[
      { key: 'cleanup', label: t('ui.mediaCleanup'), icon: 'eraser', count: cleanup.all('ghosts').length || undefined },
      { key: 'security', label: t('ui.securityAlerts'), icon: 'shield', count: alerts.length || undefined, tone: alerts.some(alert => alert.severity === 'critical') ? 'ar-red' : 'ar-amber' },
      { key: 'logs', label: t('ui.logsEngine'), icon: 'activity' },
    ]}
  />
  <div id="ar-health-panel" role="tabpanel" aria-labelledby="ar-health-{tab}">
    {#if tab === 'cleanup'}
      <section class="ar-section">
        <h2>{@html glyph('eraser')}{t('ui.smartMediaCleanupHygiene')}</h2>
        <p class="ar-muted">{t('ui.findAndDeleteUnplayedAbandonedOrDuplicate')}</p>
        {@render cleanupPanel()}
      </section>
    {:else if tab === 'security'}
      <SecurityPanel {admin} {alerts} {plugin} />
    {:else}
      <LogsPanel
        {admin}
        health={data}
        {monitorStatus}
        {closures}
        onclosures={count => {
          closures = count;
          redraw();
        }}
        chart={page === 'health'}
      />
    {/if}
  </div>
{/snippet}

{#if !redirected}
  <!-- One element to replace, so that the page keeps its scroll position. -->
  {#key revision}
    <div
      class="admin-recovery {view === 'server-compare' ? 'ar-compare' : view === 'cleanup' ? 'ar-cleanup-page' : 'ar-health-page'}"
      bind:this={container}
    >
      {#if loading}
        <div class="ar-loading" role="status">{t('common.loading')}</div>
      {:else if failure}
        <div class="ar-error" role="alert">{failure} <ActionButton action="retry" label={t('common.refresh')} onclick={load} /></div>
      {:else if view === 'cleanup'}
        <PageHeader title={t('cleanup.title')} />
        {@render cleanupPanel()}
        <details class="ar-go-extras">
          <summary>{t('ui.databaseMaintenance')}</summary>
          <p><a href="/admin/maintenance" data-link>{t('ui.orphanedSessions')} · {t('ui.duplicateUsers')} · {t('ui.fragmentedPlays')}</a></p>
        </details>
      {:else if view === 'plugin-diagnostics'}
        <PageHeader title={t('pluginHealth.title')} help={t('pluginHealth.description')} icon="health" />
        <PluginPanel {admin} {plugin} />
      {:else if comparison}
        <ServerCompare {admin} data={comparison} />
      {:else if health}
        {@render healthPage(health)}
      {/if}
    </div>
  {/key}
{/if}

{#if deleting}
  <DeleteDialog {admin} media={deleting} onclose={() => { deleting = undefined; }} ondeleted={load} />
{/if}
