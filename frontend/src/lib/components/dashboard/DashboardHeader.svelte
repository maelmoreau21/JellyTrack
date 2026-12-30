<script lang="ts">
  // Title, filters by media, server and period, and the refresh button.
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { icons } from './icons';
  import type { DashboardData, ServerOption } from './types';

  let { servers, data, onfilter, onrefresh }: {
    servers: ServerOption[];
    data: DashboardData | undefined;
    onfilter: () => void;
    onrefresh: () => void;
  } = $props();

  const { app, t, view, feed } = useDashboard();
  const { State, Utils, I18n, Toast, Modal } = app;

  const mediaButtons: { type: string; icon: keyof typeof icons; label: string }[] = [
    { type: '', icon: 'filter', label: t('common.all') },
    { type: 'Movie', icon: 'film', label: t('media.movies') },
    { type: 'Series', icon: 'tv', label: t('media.series') },
    { type: 'Audio', icon: 'music', label: t('media.music') },
    { type: 'Book', icon: 'openBook', label: t('media.books') },
  ];
  const ranges = [
    { value: '1d', label: t('timeRange.last24h') },
    { value: '7d', label: t('timeRange.last7d') },
    { value: '30d', label: t('timeRange.last30d') },
    { value: '90d', label: t('timeRange.90d') },
    { value: '365d', label: t('timeRange.365d') },
    { value: 'all', label: t('common.all') },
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

<div class="page-header dashboard-header">
  <div class="page-header-left">
    <h1 class="page-title">{t('dashboard.title')}</h1>
    <div class="header-filter-bar" id="dash-media-filter">
      {#each mediaButtons as { type, icon, label } (type)}
        <button class={['header-filter-btn', { active: view.isMediaActive(type) }]} data-type={type} aria-pressed={view.isMediaActive(type)} onclick={() => toggleMedia(type)}>
          <Icon name={icon} />
          <span>{label}</span>
        </button>
      {/each}
    </div>
    <div id="dash-server-filter-container" class="header-filter-bar u-inline-flex" hidden={!serverButtons.length}>
      {#each serverButtons as { id, name }, index (index)}
        <button class={['header-filter-btn', { active: view.isServerActive(id) }]} data-server-id={id} aria-pressed={view.isServerActive(id)} onclick={() => toggleServer(id)}>
          <Icon name={index ? 'server' : 'filter'} />
          <span>{name}</span>
        </button>
      {/each}
    </div>
  </div>
  {#if data && State.navigation.multiServer}
    <section id="dash-server-comparison" class="card">
      <h3>{t('ui.activityByServer')}</h3>
      {#each data.serverActivity || [] as row, index (index)}
        <p>{row.name} · {I18n.tn('count.plays', row.plays)} · {Utils.formatHours(row.hours)}</p>
      {/each}
    </section>
  {/if}
  <div class="page-header-right">
    <select id="dash-time-select" class="form-input" aria-label={t('timeRange.period')} value={view.range} onchange={rangeSelected}>
      <option value="1d">{t('timeRange.last24h')}</option>
      <option value="7d">{t('timeRange.last7d')}</option>
      <option value="30d">{t('timeRange.last30d')}</option>
      <option value="all">{t('timeRange.allTime')}</option>
      <option value="custom">{t('timeRange.custom')}</option>
      <option value="90d">{t('timeRange.90d')}</option>
      <option value="365d">{t('timeRange.365d')}</option>
    </select>
    <div class="time-pills-bar hidden" id="dash-time-range">
      {#each ranges as { value, label } (value)}
        <button class={['time-pill-btn', { active: view.range === value }]} data-range={value} onclick={() => chooseRange(value)}>{label}</button>
      {/each}
    </div>
    <button class="btn btn-secondary btn-sm" id="btn-refresh-dashboard" title={t('ui.refreshData')} onclick={onrefresh}>
      <Icon name="refresh" />
    </button>
  </div>
</div>
