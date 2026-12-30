<script lang="ts">
  // Slide show: one slide every 8 seconds, paused with the page or the configuration dialog.
  import { onMount } from 'svelte';
  import { icon, type App } from '../../runtime/app';
  import Configuration from './Configuration.svelte';
  import SlideBody from './SlideBody.svelte';
  import type { Deck, Translate } from './types';

  const SLIDE_MS = 8000;

  let { app, deck, t, userId, filterType, filterLabel }: {
    app: App;
    deck: Deck;
    t: Translate;
    userId: string;
    filterType: string;
    filterLabel: string;
  } = $props();

  let current = $state(0);
  let configuring = $state(false);
  let hidden = $state(document.hidden);
  let paused = $state(false);
  let customizeButton = $state<HTMLButtonElement>();
  const slide = $derived(deck.slides[current]!);
  const last = $derived(deck.slides.length - 1);

  onMount(() => {
    document.body.classList.add('wrapped-active');
    return () => document.body.classList.remove('wrapped-active');
  });

  $effect(() => {
    if (configuring || hidden || current >= last) return;
    const timer = setTimeout(() => change(1), SLIDE_MS);
    return () => clearTimeout(timer);
  });

  function change(direction: number) {
    const next = Math.max(0, Math.min(last, current + direction));
    if (next === current) return;
    current = next;
    paused = false;
  }

  function configure() {
    configuring = true;
  }

  function closeConfiguration() {
    configuring = false;
    customizeButton?.focus();
  }

  function keydown(event: KeyboardEvent) {
    if (configuring || (event.target as Element).closest('input, select, textarea, button')) return;
    if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
      event.preventDefault();
      change(event.key === 'ArrowRight' ? 1 : -1);
    } else if (event.key === 'Escape') {
      void app.Router.navigate(`/users/${encodeURIComponent(userId)}`);
    }
  }

  function visibilitychange() {
    hidden = paused = document.hidden;
  }
</script>

<svelte:document onkeydown={keydown} onvisibilitychange={visibilitychange} />

<!-- A new slide is a new element: its entrance and its progress bar start again. -->
{#key current}
  <section class={['wrapped-recovery', `wrapped-theme-${slide.theme}`, { 'wrapped-paused': paused }]} aria-label="JellyTrack Wrapped {deck.year}">
    <div class="wrapped-progress" aria-label="{current + 1} / {deck.slides.length}">
      {#each deck.slides as _, index}
        <span><i class={index < current ? 'complete' : index === current ? 'playing' : ''}></i></span>
      {/each}
    </div>
    <div class="wrapped-touch-zones">
      <button data-wrap-zone="-1" aria-label={t('back')} onclick={() => change(-1)}></button>
      <button data-wrap-zone="1" aria-label={t('next')} onclick={() => change(1)}></button>
    </div>
    <article class="wrapped-slide" aria-live="polite">
      <span class="wrapped-icon" aria-hidden="true">{@html icon(slide.icon)}</span>
      <h2>{slide.subtitle}</h2>
      <h1>{slide.title}</h1>
      <div class="wrapped-slide-content">
        <SlideBody {app} {deck} {t} content={slide.content} onconfigure={configure} bind:customizeButton />
      </div>
    </article>
    <nav class="wrapped-controls">
      <button id="btn-wrap-prev" disabled={current === 0} onclick={() => change(-1)}>{@html icon('chevronLeft')} {t('back')}</button>
      <div>
        <span>{deck.year}{filterLabel ? ` • ${filterLabel}` : ''}</span>
        <small>{current + 1} / {deck.slides.length}</small>
        <button id="wrapped-config-nav" onclick={configure}>{t('customize')}</button>
      </div>
      <button id="btn-wrap-next" disabled={current === last} onclick={() => change(1)}>{t('next')} {@html icon('chevronRight')}</button>
    </nav>
    {#if configuring}
      <Configuration
        {app}
        {t}
        {filterType}
        years={deck.data.availableYears?.length ? deck.data.availableYears : [deck.year]}
        year={deck.year}
        onclose={closeConfiguration}
      />
    {/if}
  </section>
{/key}
