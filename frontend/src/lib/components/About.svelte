<script lang="ts">
  import type { AboutContext } from '../view-renderers';
  import AboutIcon from './AboutIcon.svelte';
  let { i18n, locale, version }: AboutContext = $props();
  const text = (key: string, params: Record<string, string> = {}) => String(i18n.t('about.' + key, params));
  const ui = (key: string) => String(i18n.t('ui.' + key));
  const features = $derived(i18n.t('about.featuresList'));
  const stack = $derived([
    ['server', 'Rust / Axum', '0.8.9', ui('nativeHttpServerAndStandaloneBinary')],
    ['palette', 'SvelteKit / Svelte', '5.63', ui('compiledInterfaceEmbeddedInTheBinary')],
    ['database', 'SQLite / PostgreSQL', '', ui('persistentStorageAndSqlMigrations')],
    ['chart', 'Chart.js', '4.6.4', ui('interactiveChartLibrary')],
    ['shield', 'OpenID Connect / Sessions', '', ui('jellyfinAndOpenidConnectAuthentication')],
    ['clock', 'Tokio', '1.55', text('techCron')]
  ]);
</script>

<div class="about-historical">
  <header class="about-historical-heading">
    <div class="about-historical-brand"><img src="/assets/logo.svg" alt="Logo" width="48" height="48"><h1>JellyTrack</h1></div>
    <p>{text('description')}</p>{#if version}<div class="about-historical-version">{text('version', { version })}</div>{/if}
  </header>
  <section class="about-historical-card">
    <header><h2 class="about-heart"><AboutIcon name="heart" /><span>{text('features')}</span></h2></header>
    <div class="about-historical-content"><ul class="about-historical-features">
      {#each Array.isArray(features) ? features : [] as feature}<li><span aria-hidden="true">•</span>{String(feature)}</li>{/each}
    </ul></div>
  </section>
  <section class="about-historical-card">
    <header><h2 class="about-server"><AboutIcon name="server" /><span>{text('technologies')}</span></h2></header>
    <div class="about-historical-content"><div class="about-historical-stack">
      {#each stack as [glyph, name, installed, description]}
        <article><AboutIcon name={glyph} /><div><div class="about-historical-tech-name"><strong>{name}</strong>{#if installed}<small>v{installed}</small>{/if}</div><p>{description}</p></div></article>
      {/each}
    </div></div>
  </section>
  <section class="about-historical-card">
    <header><h2><AboutIcon name="branch" /><span>{text('linksCredits')}</span></h2></header>
    <div class="about-historical-content"><div class="about-historical-links">
      <a href="https://github.com/maelmoreau21/JellyTrack" target="_blank" rel="noopener noreferrer"><AboutIcon name="branch" />{text('githubSource')}<AboutIcon name="external" /></a>
      <a href="https://jellyfin.org" target="_blank" rel="noopener noreferrer"><AboutIcon name="play" />{text('jellyfinLink')}<AboutIcon name="external" /></a>
    </div><p class="about-historical-credit">{text('openSourceNote')}</p></div>
  </section>
  <details class="about-historical-extras"><summary>{String(i18n.t('nav.serverExtras'))}</summary><ul>
    <li>{ui('standaloneExecutionNoNodeJsServiceOr')}</li>
    <li>{ui('sqliteOrPostgresqlStorageWithAutomaticMigrations')}</li>
    <li>{ui('secureSessionsCsrfAndSsrfProtectionsAnd')}</li>
    <li>{ui('tenAvailableLanguagesFrEnDeEs')}</li>
  </ul></details>
</div>
