<script lang="ts">
  import Icon from './Icon.svelte';
  import { useDashboard } from './context';
  import type { HealthData } from './types';

  let { health }: { health: HealthData } = $props();

  const { app, t } = useDashboard();
  const { Utils } = app;
  const exact = (date?: string | null) => date ? Utils.formatDateTime(date) : undefined;
  /** "Never" is said only of a job whose state is known. */
  const ago = (job: object | undefined, date?: string | null) => Utils.timeAgo(date) || (job ? t('dashboard.neverDone') : '—');

  const monitor = $derived(health.status?.monitor);
  const sync = $derived(health.status?.sync);
  const backup = $derived(health.status?.backup);
  const tracking = $derived.by(() => {
    if (monitor?.status === 'error') return { text: t('dashboard.trackingError'), tone: 'app-chip-error' };
    if (monitor?.status === 'idle' && !monitor.lastPollAt) return { text: t('dashboard.trackingWaiting'), tone: '' };
    return { text: t('dashboard.trackingActive'), tone: 'app-chip-success' };
  });
  const orphans = $derived(health.counts?.openPlaybackOrphans || 0);
  const excluded = $derived((health.excludedLibraries || []).length);
</script>

<div class="system-health-bar">
  <div class="app-chip {tracking.tone}">
    <Icon name="pulse" />
    <span>{tracking.text}</span>
  </div>
  <div class="app-chip" title={exact(monitor?.lastPollAt)}>
    <Icon name="clock" tone="text-blue" />
    <span>{t('dashboard.lastCheckWhen', { when: ago(monitor, monitor?.lastPollAt) })}</span>
  </div>
  <div class="app-chip" title={exact(sync?.lastSuccessAt)}>
    <Icon name="refresh" tone="text-amber" />
    <span>{t('dashboard.lastSyncWhen', { when: ago(sync, sync?.lastSuccessAt) })}</span>
  </div>
  <a class="app-chip" href="/settings/dataBackups" data-link title={exact(backup?.lastSuccessAt)}>
    <Icon name="server" tone="text-emerald" />
    <span>{t('dashboard.lastBackupWhen', { when: ago(backup, backup?.lastSuccessAt) })}</span>
  </a>
  {#if orphans > 0}<a class="app-chip app-chip-warning" href="/admin/health" data-link>{app.I18n.tn('count.unclosedPlays', orphans)}</a>{/if}
  {#if excluded > 0}<a class="app-chip" href="/settings/media" data-link>{t('dashboard.excludedLibraries')}: {excluded}</a>{/if}
</div>
