<script lang="ts">
  // Statistics and playback history of one user.
  import { onMount, untrack } from 'svelte';
  import type { App } from '../runtime/app';
  import ActivityChart from '../components/profile/ActivityChart.svelte';
  import ProfileCard from '../components/profile/ProfileCard.svelte';
  import ProfileHeader from '../components/profile/ProfileHeader.svelte';
  import ProfileHistory from '../components/profile/ProfileHistory.svelte';
  import ProfileLive from '../components/profile/ProfileLive.svelte';
  import ProfileLoading from '../components/profile/ProfileLoading.svelte';
  import ProfileMenus from '../components/profile/ProfileMenus.svelte';
  import ProfileMetrics from '../components/profile/ProfileMetrics.svelte';
  import ProfileSession from '../components/profile/ProfileSession.svelte';
  import ProfileStatistics from '../components/profile/ProfileStatistics.svelte';
  import { ProfileHistoryModel } from '../components/profile/profile-history.svelte';
  import type { ProfileData } from '../components/profile/types';

  let { app, userId: requestedId }: { app: App; userId: string } = $props();
  const { API, I18n, Router, State, Utils } = untrack(() => app);
  const userId = untrack(() => requestedId);
  const signal = State.pageController.signal;
  const user = State.user;

  const t = (key: string, params?: Record<string, string>) => String(I18n.t(key, params));

  const isMe = ['me', '@me'].includes(userId);
  const localAccount = isMe && user?.jellyfinUserId === 'local-admin';
  /** Users may only open their own profile. */
  const ownProfile = user && !user.isAdmin && user.jellyfinUserId && !isMe && user.jellyfinUserId !== userId ? user.jellyfinUserId : null;
  const linkable = State.navigation.multiServer && !user?.isAdmin;

  let data = $state.raw<ProfileData | null>(null);
  let history = $state.raw<ProfileHistoryModel | null>(null);
  let error = $state('');

  onMount(() => {
    if (ownProfile) void Router.navigate('/users/' + encodeURIComponent(ownProfile));
    else if (!localAccount) void load();
  });

  async function load() {
    const params = new URLSearchParams(location.search);
    if (params.get('q') && !params.get('query')) params.set('query', params.get('q')!);
    if (params.get('historyPage') && !params.get('page')) params.set('page', params.get('historyPage')!);
    try {
      const answer = await API.getJSON<ProfileData>('/api/users/' + encodeURIComponent(userId) + '?' + params);
      if (signal.aborted) return;
      history = new ProfileHistoryModel(app, userId, params, answer);
      data = answer;
    } catch (reason) {
      if (!signal.aborted) error = (reason as Error).message;
    }
  }
</script>

{#snippet linkAccounts()}
  {#if linkable}
    <p><a href="/accounts" data-link>{t('ui.linkMyJellyfinAccountsAndCreate')}</a></p>
  {/if}
{/snippet}

{#if localAccount}
  <section class="jt-profile">
    {@render linkAccounts()}
    <header class="profile-header">
      <div class="profile-identity">
        <div>
          <h1>{t('nav.myProfile')}</h1>
          <p>{user?.username || ''}</p>
        </div>
      </div>
    </header>
    <section class="card u-p-1_5">
      <h2>{t('userProfile.localAccountTitle')}</h2>
      <p>{t('userProfile.localAccountDescription')}</p>
    </section>
  </section>
{:else if !ownProfile}
  <section class="jt-profile" aria-busy={data || error ? undefined : 'true'}>
    {#if error}
      <div class="profile-empty" role="alert">{error} <button type="button" class="btn btn-secondary" id="profile-retry" onclick={() => Router.renderCurrent()}>{t('common.retry')}</button></div>
    {:else if data && history}
      {@render linkAccounts()}
      <ProfileHeader {app} {data} {userId} username={history.username} />
      {#if State.navigation.multiServer}
        <section class="profile-card profile-server-activity">
          <h3>{t('ui.activityByServer')}</h3>
          {#each data.serverActivity || [] as server}
            <p>{server.name} · {I18n.tn('count.plays', server.stats?.sessionsCount)} · {Utils.formatHours(server.stats?.totalHours)}</p>
          {/each}
        </section>
      {/if}
      <ProfileLive {app} {data} {userId} />
      <ProfileMetrics {app} stats={data.stats || {}} />
      <ProfileCard title={t('userProfile.activity30d')} description={t('userProfile.activity30dDesc')} class="profile-activity-card">
        <ActivityChart {app} activity={data.activity30d || []} />
      </ProfileCard>
      {#if data.charts?.hasHistory}
        <ProfileStatistics {app} charts={data.charts} />
      {/if}
      <ProfileHistory {app} model={history} />
      <ProfileMenus {app} model={history} />
      {#if history.session}
        <ProfileSession {app} item={history.session} username={history.username} onclose={() => { if (history) history.session = null; }} />
      {/if}
    {:else}
      <ProfileLoading />
    {/if}
  </section>
{/if}
