<script lang="ts">
  // Monthly recap, its image and the Discord post.
  import { onMount, untrack } from 'svelte';
  import MediaTabs from '../components/MediaTabs.svelte';
  import { drawInfographic } from '../components/newsletter/infographic';
  import { mediaTypeLabel, posterUrl, prepareRecap, type Recap, type RecapResponse } from '../components/newsletter/recap';
  import { icon, type App } from '../runtime/app';
  import { downloadUrl } from '../runtime/download';

  let { app }: { app: App } = $props();
  const { State, Utils, I18n, API, Modal } = untrack(() => app);
  const signal = State.pageController.signal;
  const t = (key: string) => String(I18n.t(key));

  let recap = $state.raw<Recap>();
  let failure = $state<string>();
  let result = $state<{ message: string; error: boolean }>();
  let posting = $state(false);

  onMount(async () => {
    try {
      const data = await API.getJSON<RecapResponse>('/api/newsletter');
      if (!signal.aborted) recap = prepareRecap(data, State.locale);
    } catch (error) {
      if (!signal.aborted) failure = (error as Error).message;
    }
  });

  function download() {
    try {
      downloadUrl(`jellytrack_rewind_${new Date().toISOString().slice(0, 10)}.png`, drawInfographic(app, recap!));
      result = { message: t('ui.infographicDownloaded'), error: false };
    } catch (error) {
      result = { message: (error as Error).message, error: true };
    }
  }

  async function post() {
    if (posting) return false;
    posting = true;
    try {
      const response = await API.postJSON<{ message?: string }>('/api/newsletter/discord-post', {});
      result = { message: response.message || t('ui.recapPostedToDiscord'), error: false };
    } catch (error) {
      result = { message: (error as Error).message, error: true };
      return false;
    } finally {
      posting = false;
    }
  }

  const confirmPost = () => Modal.showAction({
    title: t('ui.postToDiscord'),
    body: postBody,
    confirmText: t('ui.post'),
    onConfirm: post,
  });
</script>

{#snippet postBody()}
  <p>{t('ui.sendThisRecapToTheConfiguredDiscord')}</p>
{/snippet}

{#snippet noData(className?: string)}
  <p class={className}>{t('common.noData')}</p>
{/snippet}

{#snippet complements({ media, users, leader }: Recap)}
  <details class="rewind-complements">
    <summary>{t('ui.additionalRankings')}</summary>
    <div class="dash-grid-2">
      <section>
        <h3>{t('ui.moreMediaThisMonth')}</h3>
        {#each media.slice(3) as item}
          <div class="newsletter-top-item"><span>{item.title}</span><span>{Utils.formatHours(item.hours)} · {I18n.tn('count.plays', item.plays)}</span></div>
        {:else}
          {@render noData()}
        {/each}
      </section>
      {#if leader}
        <section>
          <h3>{t('ui.moreViewers')}</h3>
          {#each users.slice(1) as user}
            <div class="newsletter-top-item"><span>{user.username}</span><span>{Utils.formatHours(user.hours)}</span></div>
          {:else}
            {@render noData()}
          {/each}
        </section>
      {/if}
    </div>
  </details>
{/snippet}

{#if failure !== undefined}
  <div class="empty-state" role="alert">{failure}</div>
{:else}
  <div class="newsletter-recovery">
    <MediaTabs {app} />
    {#if !recap}
      <div class="newsletter-loading skeleton u-h-500px"></div>
    {:else}
      {const { media, users, leader } = $derived(recap)}
      <article class="rewind-card">
        <header class="rewind-hero">
          <span class="rewind-sparkles" aria-hidden="true">{@html icon('sparkles')}</span>
          <h1>JellyTrack Rewind</h1>
          <p>{t('newsletter.monthlyRecap')}</p>
          <time>{recap.dateRange}</time>
        </header>
        <div class="rewind-content">
          <div class="rewind-metrics">
            <div class="rewind-metric">
              <span aria-hidden="true">{@html icon('clock')}</span>
              <strong class="metric-glow-emerald">{Utils.formatHours(recap.totalHours)}</strong>
              <p>{t('newsletter.hoursWatched')}</p>
            </div>
            <div class="rewind-metric">
              <span aria-hidden="true">{@html icon('playCircle')}</span>
              <strong class="metric-glow-blue">{Utils.formatNumber(recap.totalPlays)}</strong>
              <p>{t('newsletter.totalPlays')}</p>
            </div>
          </div>
          <section class="rewind-podium">
            <h2>{@html icon('trophy')} {t('newsletter.videoPodium')}</h2>
            {#each media.slice(0, 3) as item, index}
              {const poster = $derived(posterUrl(item))}
              <div class="rewind-podium-item">
                <strong class="rewind-rank">{index + 1}</strong>
                <div class="rewind-poster">
                  {#if poster}<img src={poster} alt={item.title ?? ''} loading="lazy" data-hide-on-error>{/if}
                </div>
                <div class="rewind-media-title"><h3>{item.title}</h3><p>{mediaTypeLabel(app, item.type)}</p></div>
                <strong class="metric-glow-emerald">{Utils.formatHours(item.hours)}</strong>
              </div>
            {:else}
              {@render noData('text-muted-foreground')}
            {/each}
          </section>
          {#if leader}
            <section class="rewind-viewer">
              <span class="rewind-viewer-icon" aria-hidden="true">{@html icon('users')}</span>
              <div><p>{t('newsletter.bestViewer')}</p><h2>{leader.username}</h2></div>
              <div class="rewind-viewer-hours">
                <strong class="metric-glow-violet">{Utils.formatHours(Math.round(leader.hours || 0))}</strong>
                <p>{t('newsletter.hoursWatched')}</p>
              </div>
            </section>
          {/if}
        </div>
      </article>
      <div class="rewind-actions">
        <button class="btn btn-primary" id="btn-download-rewind" onclick={download}>{@html icon('download')} {t('ui.downloadInfographicPng')}</button>
        {#if State.navigation.newsletterPost}
          <button class="btn btn-secondary" id="btn-post-discord" disabled={posting} onclick={confirmPost}>{@html icon('send')} {t('ui.postToDiscord')}</button>
        {/if}
      </div>
      <p id="rewind-result" class={result && (result.error ? 'text-danger' : 'text-emerald')} role="status" aria-live="polite">{result?.message}</p>
      {#if media.length > 3 || users.length > 1}{@render complements(recap)}{/if}
    {/if}
  </div>
{/if}
