<script lang="ts">
  import { untrack } from 'svelte';
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { DashboardData } from './types';

  let { data }: { data: DashboardData } = $props();

  const { app, t, view } = useDashboard();
  // Computed once: the links describe the data on screen, not a filter still loading.
  const links = untrack(() => ['Movie', 'Episode', 'Audio', 'AudioBook'].map(type => view.historyURL({ type })));
  const breakdown = $derived(data.breakdown || {});
  const cards = $derived([
    { title: 'moviesCard', icon: 'film', tone: 'blue', color: '3b82f6', views: breakdown.movieViews, unit: 'moviesViews', hours: breakdown.movieHours, activity: 'moviesWatched' },
    { title: 'seriesCard', icon: 'tv', tone: 'emerald', color: '10b981', views: breakdown.seriesViews, unit: 'seriesPlays', hours: breakdown.seriesHours, activity: 'seriesWatched' },
    { title: 'musicCard', icon: 'music', tone: 'amber', color: 'f59e0b', views: breakdown.musicViews, unit: 'musicTitles', hours: breakdown.musicHours, activity: 'musicListened' },
    { title: 'booksCard', icon: 'book', tone: 'violet', color: 'a855f7', views: breakdown.booksViews, unit: 'booksOpened', hours: breakdown.booksHours, activity: 'booksSpent' },
  ] as const);
</script>

<div class="stat-grid-4">
  {#each cards as card, index (card.title)}
    <a href={links[index]} data-link class="breadcrumb-card">
      <div class="u-flex u-justify-space-between u-items-center">
        <span class="u-fs-0_82 u-fw-600 u-opacity-0_8">{t(`dashboard.${card.title}`)}</span>
        <Icon name={card.icon} tone="text-{card.tone}" />
      </div>
      <div class="metric-glow-{card.tone} u-fs-1_6 u-fw-800">{card.views || 0} <span class="u-fs-0_8 u-fw-400 u-muted">{t(`dashboard.${card.unit}`)}</span></div>
      <div class="u-fs-0_75 u-c-{card.color} u-fw-600">{app.Utils.formatHours(card.hours)} {t(`dashboard.${card.activity}`)}</div>
    </a>
  {/each}
</div>
