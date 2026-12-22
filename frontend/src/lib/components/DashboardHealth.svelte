<script lang="ts">
  import type { DashboardHealthContext } from '../dashboard-status-types';
  let { context }: { context: DashboardHealthContext } = $props();
  let override = $state<DashboardHealthContext | undefined>();
  const current = $derived(override ?? context);
  const health = $derived(current.health);
  const isErr = $derived(health.status?.monitor?.status === 'error');
  const never = $derived(current.t('ui.never'));
  const lastPoll = $derived(current.timeAgo(health.status?.monitor?.lastPollAt) || never);
  const lastSync = $derived(current.timeAgo(health.status?.sync?.lastSuccessAt) || never);
  const lastBackup = $derived(current.timeAgo(health.status?.backup?.lastSuccessAt) || never);
  const counts = $derived(health.counts || { activeStreams: 0, openPlaybackOrphans: 0 });
  const excludedCount = $derived((health.excludedLibraries || []).length);
  const t = (key: string) => current.t(key);
  export function update(next: DashboardHealthContext): void { override = next; }
</script>
            <div class="system-health-bar">
              <div class="app-chip {isErr ? 'app-chip-error' : 'app-chip-success'}">
                <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="22 12 18 12 15 21 9 3 6 12 2 12"/></svg>
                <span>{t('dashboard.monitor')} {isErr ? t('dashboard.monitorError') : t('dashboard.monitorActive')}</span>
              </div>
              <div class="app-chip">
                <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>
                <span>{t('dashboard.lastPoll')}: {lastPoll}</span>
              </div>
              <div class="app-chip">
                <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21.5 2v6h-6M21.34 15.57a10 10 0 1 1-.57-8.38l5.67-5.67"/></svg>
                <span>{t('dashboard.lastSync')}: {lastSync}</span>
              </div>
              <div class="app-chip">
                <svg class="nav-icon text-emerald" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/></svg>
                <span>{t('dashboard.lastBackup')}: {lastBackup}</span>
              </div>
              {#if (counts.openPlaybackOrphans || 0) > 0}<a class="app-chip app-chip-warning" href="/admin/health" data-link>{counts.openPlaybackOrphans} {t('ui.orphanPlaybacks')}</a>{/if}
              {#if excludedCount > 0}<a class="app-chip" href="/settings/media" data-link>{t('dashboard.excludedLibraries')}: {excludedCount}</a>{/if}
            </div>
