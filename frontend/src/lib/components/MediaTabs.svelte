<script lang="ts">
  // Tabs of the media library pages.
  import { icon, type App } from '../runtime/app';

  let { app, active = '' }: { app: App; active?: string } = $props();
  const t = (key: string) => String(app.I18n.t(key));

  const tabs = $derived([
    { value: 'media', route: 'all', label: 'allMedia', glyph: 'film' },
    { value: 'popular', route: 'popular', label: 'popularTab', glyph: 'trophy' },
    ...(app.State.user?.isAdmin ? [{ value: 'analysis', route: 'analysis', label: 'deepAnalysisTitle', glyph: 'chart' }] : []),
    { value: 'collections', route: 'collections', label: 'libraries', glyph: 'layers' },
  ]);
</script>

<nav class="historical-settings-tabs media-tabs" aria-label={t('nav.library')}>
  {#each tabs as tab (tab.route)}
    <a
      data-link
      href="/media/{tab.route}"
      class={{ active: active === tab.value }}
      aria-current={active === tab.value ? 'page' : undefined}
    >{@html icon(tab.glyph)}<span>{t('media.' + tab.label)}</span></a>
  {/each}
</nav>
