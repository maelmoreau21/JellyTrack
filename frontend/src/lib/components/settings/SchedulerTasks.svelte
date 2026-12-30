<script lang="ts">
  import { icon } from '../../runtime/app';
  import { schedulerIntervals, type Payload, type SettingsModel, type TaskResult, type Translate } from './operations';
  import SchedulerTask, { type Task } from './SchedulerTask.svelte';
  import SettingsCard from './SettingsCard.svelte';
  import { symbol } from './symbols';

  let { model, t, run }: { model: SettingsModel; t: Translate; run: (url: string, payload: Payload) => Promise<TaskResult> } = $props();

  const intervals = $derived(schedulerIntervals(model));
  const tasks = $derived<Task[]>([
    { title: 'recentSync', description: 'recentSyncDesc', url: '/api/sync', payload: { mode: 'recent' }, hours: intervals.recentSyncEveryHours, color: 'sky', glyph: symbol('refresh') },
    { title: 'fullSync', description: 'fullSyncDesc', url: '/api/sync', payload: { mode: 'full' }, hours: intervals.fullSyncEveryHours, color: 'violet', glyph: symbol('refresh') },
    { title: 'integrityCheckTask', description: 'integrityCheckTaskDesc', url: '/api/admin/integrity-cleanup', payload: {}, hours: intervals.integrityCheckEveryHours, color: 'emerald', glyph: icon('shield') },
    { title: 'backupTask', description: 'backupTaskDesc', url: '/api/backup/auto/trigger', payload: {}, hours: intervals.backupEveryHours, color: 'amber', glyph: symbol('save') },
    { title: 'consolidateHistoryTask', description: 'consolidateHistoryTaskDesc', url: '/api/admin/consolidate-history', payload: {}, hours: null, color: 'purple', glyph: icon('layers') },
  ]);
</script>

<SettingsCard title={t('settings.taskScheduler')} description={t('settings.taskSchedulerDesc')}>
  <div class="settings-tasks">
    {#each tasks as task, index (task.title)}
      <SchedulerTask {task} {index} {t} {run} />
    {/each}
  </div>
</SettingsCard>
