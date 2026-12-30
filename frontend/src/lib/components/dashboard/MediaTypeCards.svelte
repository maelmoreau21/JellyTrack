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
    { title: 'moviesCard', icon: 'film', views: breakdown.movieViews, unit: 'moviesViews', hours: breakdown.movieHours, activity: 'moviesWatched' },
    { title: 'seriesCard', icon: 'tv', views: breakdown.seriesViews, unit: 'seriesPlays', hours: breakdown.seriesHours, activity: 'seriesWatched' },
    { title: 'musicCard', icon: 'music', views: breakdown.musicViews, unit: 'musicTitles', hours: breakdown.musicHours, activity: 'musicListened' },
    { title: 'booksCard', icon: 'openBook', views: breakdown.booksViews, unit: 'booksOpened', hours: breakdown.booksHours, activity: 'booksSpent' },
  ] as const);
</script>

<div class="kpi-strip kpi-strip-small">
  {#each cards as card, index (card.title)}
    <a href={links[index]} data-link class="kpi">
      <span class="kpi-icon tone-series-{index + 1}"><Icon name={card.icon} /></span>
      <span class="kpi-label">{t(`dashboard.${card.title}`)}</span>
      <span class="kpi-value">{card.views || 0}<small>{t(`dashboard.${card.unit}`)}</small></span>
      <span class="kpi-note">{app.Utils.formatHours(card.hours)} {t(`dashboard.${card.activity}`)}</span>
    </a>
  {/each}
</div>
