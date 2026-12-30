<script lang="ts">
  // Tabs of the settings pages.
  import { icon } from '../../runtime/app';

  let { path, t, heading = false }: {
    path: string;
    t: (key: string) => unknown;
    /** For the pages whose first visible title is already the one of a card. */
    heading?: boolean;
  } = $props();

  const tabs = [
    ['jellyfin', 'jellyfinTitle', 'server'],
    ['plugin/security', 'authSecurity', 'shield'],
    ['media', 'mediaSettings', 'media'],
    ['scheduler', 'taskScheduler', 'calendar'],
    ['dataBackups', 'dataBackups', 'database'],
    ['notifications', 'notifications', 'bell'],
    ['wrapped', 'wrappedTab', 'gift'],
  ] as const;
  const isActive = (route: string) => route === 'jellyfin' ? path === '/settings/jellyfin' : path.startsWith('/settings/' + route);
  const title = $derived(tabs.find(([route]) => isActive(route))?.[1]);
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
{#if heading && title}<h1 class="visually-hidden">{t('settings.' + title)}</h1>{/if}
