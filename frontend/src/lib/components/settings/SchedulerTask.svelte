<script lang="ts">
  // One server task that can be started by hand, with its last answer.
  import type { Payload, TaskResult, Translate } from './operations';
  import { symbol } from './symbols';

  export interface Task {
    title: string;
    description: string;
    url: string;
    payload: Payload;
    /** Hours between two runs; null for the daily task. */
    hours: number | null | undefined;
    color: string;
    glyph: string;
  }

  let { task, index, t, run }: { task: Task; index: number; t: Translate; run: (url: string, payload: Payload) => Promise<TaskResult> } = $props();

  let running = $state(false);
  let result = $state.raw<TaskResult>();
  let failure = $state('');

  const examples = $derived(result?.preview?.samples || result?.unresolvedSamples || []);
  const hasBackup = $derived(result?.backupURL?.startsWith('/api/admin/library-repair-backup/'));
  const frequency = $derived.by(() => {
    if (task.hours === 0) return t('settings.manualOnly');
    if (task.hours) return t('settings.schedulerEveryHours', { hours: task.hours });
    return t('settings.dailyAtTime', { time: '03:45 UTC' });
  });

  async function start() {
    running = true;
    try {
      result = await run(task.url, task.payload);
      failure = '';
    } catch (error) {
      result = undefined;
      failure = (error as Error).message || t('common.networkError');
    } finally {
      running = false;
    }
  }
</script>

<div class="settings-task {task.color}">
  <div>
    <h3>{@html task.glyph}{t('settings.' + task.title)}</h3>
    <p class="settings-help">{t('settings.' + task.description)}</p>
    <small>{@html symbol('clock')}{frequency}</small>
    <div class="settings-task-feedback" data-task-feedback={index} role={failure ? 'alert' : 'status'}>
      {#if failure}
        {failure}
      {:else if result}
        {result.message || t('common.success')}
        {#if hasBackup}
          <br><a class="btn btn-secondary btn-sm" href={result.backupURL} download="">{t('settings.downloadRepairBackup')}</a>
        {/if}
        {#if examples.length}
          <details>
            <summary>{t('ui.unidentifiedMediaExamples')}</summary>
            <ul>
              {#each examples as item}
                <li>{item.title} — {item.reason} ({item.remoteId})</li>
              {/each}
            </ul>
          </details>
        {/if}
      {/if}
    </div>
  </div>
  <button
    type="button"
    class="btn btn-secondary"
    data-action="run-task"
    data-index={index}
    data-url={task.url}
    data-payload={JSON.stringify(task.payload)}
    disabled={running}
    aria-busy={running ? 'true' : undefined}
    onclick={start}
  >{#if running}{t('common.running')}{:else}{@html symbol('play')}{t('common.run')}{/if}</button>
</div>
