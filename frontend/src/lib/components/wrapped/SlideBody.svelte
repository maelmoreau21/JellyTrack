<script lang="ts">
  // Content of one slide, below its title.
  import { icon, type App } from '../../runtime/app';
  import { percent } from '../../runtime/styles';
  import Ranking from './Ranking.svelte';
  import type { Deck, SlideContent, Translate } from './types';

  let { app, deck, content, t, onconfigure, customizeButton = $bindable() }: {
    app: App;
    deck: Deck;
    content: SlideContent;
    t: Translate;
    onconfigure: () => void;
    customizeButton?: HTMLButtonElement;
  } = $props();

  const data = $derived(deck.data);
  const genres = $derived(data.topGenres || []);
  const months = $derived(data.monthlyHours || []);
  const maxMonth = $derived(Math.max(0, ...months.map(month => Number(month.hours) || 0)));
  const peakSessions = $derived(data.peakHourSessions ?? data.hourCounts?.[data.peakHour!] ?? 0);
  const shareCategories = $derived(
    [['movies', '🎬'], ['series', '📺'], ['music', '🎵'], ['books', '📚']]
      .map(([key, glyph]) => ({ glyph, hours: Math.round(Number(data.categories?.[key!]?.totalSeconds || 0) / 3600) }))
      .filter(category => category.hours > 0),
  );

  async function share() {
    const { I18n, Toast } = app;
    const summary = [
      `JellyTrack Wrapped ${deck.year} — ${data.username}`,
      `${app.Utils.formatHours(deck.hours)} • ${I18n.tn('count.plays', data.totalPlays)}`,
      `${deck.topGenre} • ${deck.dayLabel}`,
    ].join('\n');
    try {
      await navigator.clipboard.writeText(summary);
      Toast.success(String(I18n.t('ui.summaryCopied')));
    } catch {
      Toast.error(String(I18n.t('ui.cannotCopyTheSummary')));
    }
  }
</script>

{#snippet noData()}
  <p class="wrapped-no-data">{t('noData')}</p>
{/snippet}

{#if content.kind === 'intro'}
  <p>{t('introContent')}</p>
  <button class="btn btn-secondary wrapped-customize" data-wrapped-config bind:this={customizeButton} onclick={onconfigure}>{t('customize')}</button>
{:else if content.kind === 'total'}
  <strong class="wrapped-number">{app.Utils.formatNumber(deck.hours)}</strong>
  <p>{t('hours')} {t('streaming')}</p>
  <p>{app.I18n.tn('count.plays', data.totalPlays)}</p>
{:else if content.kind === 'days'}
  <div class="wrapped-days-clock" aria-hidden="true"><i></i><span>{@html icon('clock')}</span></div>
{:else if content.kind === 'months'}
  {#if months.length}
    <div class="wrapped-months">
      {#each months as month}
        <div>
          <span style:height={percent(maxMonth > 0 ? Math.max(0, Number(month.hours) / maxMonth * 100) : 0)}><small>{app.Utils.formatHours(month.hours)}</small></span>
          <b>{t(month.name)}</b>
        </div>
      {/each}
    </div>
  {/if}
  {#if maxMonth > 0}
    <p>{t('bestMonth', { name: t(months.find(month => Number(month.hours) === maxMonth)?.name || 'jan'), hours: app.Utils.formatNumber(Math.round(maxMonth * 10) / 10) })}</p>
  {:else}
    {@render noData()}
  {/if}
{:else if content.kind === 'peak'}
  <strong class="wrapped-number">{deck.peakHour}</strong>
  <p>{data.totalPlays! > 0 ? t('peakContent', { bold: '', hour: deck.peakHour, count: peakSessions }) : t('noData')}</p>
{:else if content.kind === 'device'}
  <strong class="wrapped-device wrapped-device-card">{data.topDevice}</strong>
{:else if content.kind === 'genres'}
  {#if genres.length}
    <p>{t('genreFirst')}</p>
    <strong class="wrapped-device">{deck.topGenre}</strong>
    <ol class="wrapped-genres">
      {#each genres as genre}
        <li>
          <span>{genre.name}</span>
          <div class="wrapped-genre-track"><i style:width={percent(Math.round(Number(genre.count || 0) / Math.max(1, Number(genres[0]!.count || 0)) * 100))}></i></div>
          <small>{genre.count || 0}</small>
        </li>
      {/each}
    </ol>
  {:else}
    {@render noData()}
  {/if}
{:else if content.kind === 'day'}
  {#if data.totalPlays! > 0}
    <strong class="wrapped-device">{deck.dayLabel}</strong>
    <p>{t('dayContent')}</p>
  {:else}
    {@render noData()}
  {/if}
{:else if content.kind === 'ranking'}
  <Ranking {app} items={content.items} {data} {t} />
{:else if content.kind === 'category'}
  <strong class="wrapped-number">{Math.round(content.category.totalSeconds! / 3600)}</strong>
  <p>{t('hours')} {t('ofLabel', { label: content.label })}</p>
  <Ranking {app} items={content.category.topMedia} {data} {t} />
{:else}
  <div class="wrapped-share-card">
    <p class="wrapped-share-year">{t('introTitle', { year: deck.year })}</p>
    <h3>{data.username}</h3>
    <p class="wrapped-share-hours">{app.Utils.formatHours(deck.hours)} {t('streaming')}</p>
    <p>{t('genreLabel', { genre: deck.topGenre })}</p>
    <p>{t('peakLabel', { hour: deck.peakHour })}</p>
    <p>{t('favDayLabel', { day: deck.dayLabel })}</p>
    {#if shareCategories.length}
      <div class="wrapped-share-categories">
        {#each shareCategories as category}
          <span>{category.glyph} {app.Utils.formatHours(category.hours)}</span>
        {/each}
      </div>
    {/if}
  </div>
  <p class="wrapped-capture-hint">{t('captureScreen')}</p>
  <button class="btn btn-primary" id="btn-share-wrapped" onclick={share}>{app.I18n.t('ui.copySummary')}</button>
{/if}
