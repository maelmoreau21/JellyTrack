<script lang="ts">
  // Title, filters by media, server and period, and the refresh button.
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { DashboardData, ServerOption } from './types';

  let { servers, data, onfilter, onrefresh }: {
    servers: ServerOption[];
    data: DashboardData | undefined;
    onfilter: () => void;
    onrefresh: () => void;
  } = $props();

  const { app, t, view, feed } = useDashboard();
  const { State, Utils, I18n, Toast, Modal } = app;

  const mediaButtons: { type: string; label: string }[] = [
    { type: '', label: t('common.all') },
    { type: 'Movie', label: t('media.movies') },
    { type: 'Series', label: t('media.series') },
    { type: 'Audio', label: t('media.music') },
    { type: 'Book', label: t('media.books') },
  ];
  const ranges = [
    { value: '1d', label: t('timeRange.last24h') },
    { value: '7d', label: t('timeRange.last7d') },
    { value: '30d', label: t('timeRange.last30d') },
    { value: '90d', label: t('timeRange.90d') },
    { value: '365d', label: t('timeRange.365d') },
    { value: 'all', label: t('timeRange.allTime') },
    { value: 'custom', label: t('timeRange.custom') },
  ];
  const serverButtons = $derived(servers.length > 1 ? [
    { id: '', name: t('common.allServers') },
    ...servers.map(server => {
      const id = server.id || server.jellyfinServerId || '';
      return { id, name: server.name || server.url || id };
    }),
  ] : []);

  let customFrom = $state('');
  let customTo = $state('');

  function toggleMedia(type: string) {
    view.toggleMedia(type);
    onfilter();
  }

  function toggleServer(id: string) {
    view.toggleServer(id);
    onfilter();
    void feed.loadStreams();
  }

  function chooseRange(range: string) {
    if (range === 'custom') {
      askCustomRange();
      return;
    }
    view.range = range;
    onfilter();
  }

  // The list keeps the applied period while the custom dates are being chosen.
  function rangeSelected(event: Event & { currentTarget: HTMLSelectElement }) {
    const range = event.currentTarget.value;
    event.currentTarget.value = view.range;
    chooseRange(range);
  }

  function askCustomRange() {
    customFrom = view.from;
    customTo = view.to;
    Modal.showAction({
      title: t('timeRange.custom'),
      body: customRangeBody,
      confirmText: t('common.apply'),
      onConfirm: () => {
        if (!customFrom || !customTo || customFrom > customTo) {
          Toast.error(t('ui.chooseAStartDateAndA'));
          return false;
        }
        view.from = customFrom;
        view.to = customTo;
        view.range = 'custom';
        onfilter();
      },
    });
  }
</script>

{#snippet customRangeBody()}
  <div class="form-group">
    <label for="dash-custom-from">{t('common.from')}</label>
    <input id="dash-custom-from" class="form-input" type="date" bind:value={customFrom}>
  </div>
  <div class="form-group">
    <label for="dash-custom-to">{t('common.to')}</label>
    <input id="dash-custom-to" class="form-input" type="date" bind:value={customTo}>
  </div>
{/snippet}

<header class="page-header dashboard-header">
  <h1 class="page-title">{t('dashboard.title')}</h1>
  <div class="page-header-right">
    <select id="dash-time-select" class="form-input" aria-label={t('timeRange.period')} value={view.range} onchange={rangeSelected}>
      {#each ranges as { value, label } (value)}<option {value}>{label}</option>{/each}
    </select>
    <button class="btn btn-secondary btn-icon" id="btn-refresh-dashboard" title={t('ui.refreshData')} aria-label={t('ui.refreshData')} onclick={onrefresh}>
      <Icon name="refresh" />
    </button>
  </div>
</header>

<div class="toolbar">
  <div class="segmented" id="dash-media-filter">
    {#each mediaButtons as { type, label } (type)}
      <button class={{ active: view.isMediaActive(type) }} data-type={type} aria-pressed={view.isMediaActive(type)} onclick={() => toggleMedia(type)}>{label}</button>
    {/each}
  </div>
  <div id="dash-server-filter-container" class="segmented" hidden={!serverButtons.length}>
    {#each serverButtons as { id, name } (id)}
      <button class={{ active: view.isServerActive(id) }} data-server-id={id} aria-pressed={view.isServerActive(id)} onclick={() => toggleServer(id)}>{name}</button>
    {/each}
  </div>
  {#if data && State.navigation.multiServer}
    <div id="dash-server-comparison" class="toolbar-note" role="group" aria-label={t('ui.activityByServer')}>
      {#each data.serverActivity || [] as row, index (index)}
        <span><strong>{row.name}</strong> {I18n.tn('count.plays', row.plays)}, {Utils.formatHours(row.hours)}</span>
      {/each}
    </div>
  {/if}
</div>
