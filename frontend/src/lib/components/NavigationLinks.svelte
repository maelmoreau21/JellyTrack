<script lang="ts">
  import type { NavigationContext } from '../view-renderers';
  let { user, context, t, icon }: NavigationContext = $props();
  const uid = $derived(user?.jellyfinUserId && user.jellyfinUserId !== 'local-admin' && !user.jellyfinUserId.startsWith('oidc-') ? user.jellyfinUserId : '');
  type Link = [key: string, href: string, glyph: string];
  const linked = $derived(Boolean(user?.jellyfinUserId) && user?.jellyfinUserId !== 'local-admin');
  // Grouped by what one comes for; the personal pages stay last, as in most applications.
  const groups = $derived.by(() => {
    if (!user) return [];
    const newsletter: Link[] = context.newsletterVisible ? [['newsletter', '/newsletter', 'calendar']] : [];
    const own: Link[] = [['myProfile', '/users/me', 'user']];
    if ((context.multiServer || user.role === 'server_admin') && linked) own.push(['myAccounts', '/accounts', 'users']);
    if (!user.isAdmin && uid && context.wrappedVisible) own.push(['myWrapped', '/wrapped/me?combined=1', 'gift']);
    const content: Link[] = [['library', '/media', 'film'], ['recentlyAdded', '/recent', 'sparkles'], ...newsletter];
    if (!user.isAdmin) return [{ title: 'groupContent', links: content }, { title: 'groupYou', links: own }];
    const server: Link[] = [['logHealth', '/admin/health', 'health'], ...(context.multiServer ? [['serverCompare', '/admin/server-compare', 'compare'] as Link] : []), ['settings', '/settings', 'settings']];
    return [
      { title: 'groupActivity', links: [['dashboard', '/', 'dashboard'], ['logs', '/logs', 'logs'], ['users', '/users', 'users']] as Link[] },
      { title: 'groupContent', links: content },
      { title: 'groupServer', links: server },
      { title: 'groupYou', links: own },
    ];
  });
</script>

{#each groups as group (group.title)}
  <div class="nav-group" role="group" aria-label={String(t('nav.' + group.title))}>
    <div class="nav-group-title" aria-hidden="true">{String(t('nav.' + group.title))}</div>
    {#each group.links as [key, href, glyph] (key)}
      <a {href} data-link data-nav-route={href} title={String(t('nav.' + key))} aria-label={String(t('nav.' + key))}>
        <!-- Icons are trusted static Lucide paths bundled in the repository. -->
        {@html icon(glyph)}<span>{String(t('nav.' + key))}</span>
      </a>
    {/each}
  </div>
{/each}
