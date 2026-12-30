<script lang="ts">
  // Tabs of the settings pages.
  import { icon } from '../../runtime/app';

  let { path, t }: { path: string; t: (key: string) => unknown } = $props();

  const tabs = [
    ['jellyfin', 'jellyfinTitle', 'server'],
    ['plugin/security', 'authSecurity', 'shield'],
    ['media', 'mediaSettings', 'media'],
    ['scheduler', 'taskScheduler', 'calendar'],
    ['dataBackups', 'dataBackups', 'database'],
    ['notifications', 'notifications', 'bell'],
  ] as const;
  const isActive = (route: string) => route === 'jellyfin' ? path === '/settings/jellyfin' : path.startsWith('/settings/' + route);
</script>

<nav class="historical-settings-tabs" aria-label={String(t('nav.settings'))}>
  {#each tabs as [route, label, glyph] (route)}
    <a
      data-link
      href="/settings/{route}"
      class={{ active: isActive(route) }}
      aria-current={isActive(route) ? 'page' : undefined}
    >{@html icon(glyph)}<span>{t('settings.' + label)}</span></a>
  {/each}
</nav>
