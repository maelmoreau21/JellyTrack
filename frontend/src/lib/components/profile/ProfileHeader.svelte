<script lang="ts">
  import type { App } from '../../runtime/app';
  import type { ProfileData } from './types';

  let { app, data, userId, username }: { app: App; data: ProfileData; userId: string; username: string } = $props();

  const t = (key: string, params?: Record<string, string>) => String(app.I18n.t(key, params));

  let avatarFailed = $state(false);
  const jellyfinId = $derived(data.jellyfinUserId || userId);
  const initials = $derived(username.split(/\s+/).slice(0, 2).map(word => word[0] || '').join('').toUpperCase());
  const avatar = $derived('/api/jellyfin/user-image?fallback=none&userId=' + encodeURIComponent(jellyfinId)
    + (data.serverId ? '&serverId=' + encodeURIComponent(data.serverId) : ''));
  const wrappedVisible = $derived(app.State.user && (app.State.user.isAdmin || app.State.navigation.wrappedVisible));
</script>

<header class="profile-header">
  <div class="profile-identity">
    <div class="profile-avatar">
      <span>{initials}</span>
      {#if !avatarFailed}
        <img alt={username} width="72" height="72" src={avatar} onerror={() => { avatarFailed = true; }}>
      {/if}
    </div>
    <div>
      <h1>{t('userProfile.profile', { name: username })}</h1>
      {#if app.State.user?.isAdmin}<p>{t('userProfile.jellyfinId')} {jellyfinId}</p>{/if}
    </div>
  </div>
  {#if wrappedVisible}
    <a class="profile-wrapped" href="/wrapped/{encodeURIComponent(data.id || userId)}?serverId={encodeURIComponent(data.serverId || '')}" data-link>🎁 {t('userProfile.viewWrapped')}</a>
  {/if}
</header>
