<script lang="ts">
  // Scheduler and notification settings. Any other unknown address shows the tabs alone.
  import { onMount, untrack } from 'svelte';
  import NotificationsForm from '../components/settings/NotificationsForm.svelte';
  import { accepted, contains, createTaskRunner, type Payload, type SettingsModel, type Translate } from '../components/settings/operations';
  import SchedulerTasks from '../components/settings/SchedulerTasks.svelte';
  import SchedulesForm from '../components/settings/SchedulesForm.svelte';
  import SettingsTabs from '../components/settings/SettingsTabs.svelte';
  import { symbol } from '../components/settings/symbols';
  import WrappedPeriodForm from '../components/settings/WrappedPeriodForm.svelte';
  import type { App } from '../runtime/app';
  import { releaseFocus } from '../runtime/focus';

  type FormName = 'notifications' | 'schedules' | 'wrapped';

  let { app, page }: { app: App; page: string } = $props();
  const { State, I18n, API } = untrack(() => app);
  const signal = State.pageController.signal;
  const t: Translate = (key, params) => String(I18n.t(key, params));
  const runTask = createTaskRunner(untrack(() => app), t);

  let model = $state.raw<SettingsModel>();
  let failed = $state(false);
  let feedback = $state.raw<{ text: string; error?: boolean }>();
  let busy = $state<FormName | 'load' | null>(null);
  let saveLabel = $state('');
  // Fresh answers start the forms again from the saved values, together with the message above them.
  let revision = $state(0);
  let reloaded = false;

  onMount(async () => {
    try {
      await load();
      redraw();
    } catch (error) {
      if (signal.aborted) return;
      failed = true;
      showError(error);
    }
  });

  async function load() {
    const data = await API.getJSON<SettingsModel>('/api/settings');
    if (signal.aborted) return;
    model = data;
    failed = false;
    // The former page kept this label after a save, until its next visit.
    saveLabel = busy ? t('common.saving') : '';
    reloaded = true;
  }

  function redraw() {
    if (reloaded) {
      releaseFocus('.settings-body');
      revision++;
    }
    reloaded = false;
  }

  function showError(error: unknown) {
    if (!signal.aborted) feedback = { text: (error as Error).message || t('common.networkError'), error: true };
  }

  async function action(name: FormName | 'load', operation: () => Promise<void>, onsuccess: () => void) {
    if (busy) return;
    busy = name;
    try {
      await operation();
      if (!signal.aborted) onsuccess();
    } catch (error) {
      showError(error);
    } finally {
      redraw();
      busy = null;
    }
  }

  const retry = () => action('load', load, () => { feedback = undefined; });

  function save(name: FormName, payload: Payload, message = t('settings.savedSuccess')) {
    void action(name, async () => {
      const response = await API.request('/api/settings', { method: 'POST', body: payload });
      accepted(response, await response.json().catch(() => ({})), t);
      await load();
      if (!contains(model, payload)) throw new Error(t('ui.savedValuesCouldNotBeConfirmedRefresh'));
    }, () => { feedback = { text: message }; });
  }

  const formProps = (name: FormName) => ({
    model: model!,
    t,
    saveLabel,
    submitting: busy === name,
    onsave: (payload: Payload, message?: string) => save(name, payload, message),
  });
</script>

<section class="jt-settings settings-route-{page.replaceAll('/', '-')}">
  <SettingsTabs path="/settings/{page}" {t} />
  <div class="settings-body" aria-busy={busy || (!model && !failed) ? 'true' : undefined}>
    {#if !model && !failed}
      <div class="settings-loading" role="status">{t('common.loading')}</div>
    {:else}
      <!-- The message is rebuilt with the forms: the keyboard then resumes from it. -->
      {#key revision}
        <div class="settings-feedback">
          {#key feedback}
            {#if feedback}
              <div class="settings-message {feedback.error ? 'error' : 'success'}" role={feedback.error ? 'alert' : 'status'}>
                <span>{feedback.text}</span><button type="button" class="btn btn-secondary" data-action="dismiss" aria-label={t('common.close')} onclick={() => { feedback = undefined; }}>×</button>
              </div>
            {/if}
          {/key}
        </div>
        {#if failed}
          <button type="button" class="btn btn-secondary" data-action="refresh" disabled={busy === 'load'} onclick={retry}>{@html symbol('refresh')}{t('common.retry')}</button>
        {:else if model}
          {#if page === 'notifications'}
            <NotificationsForm {...formProps('notifications')} />
          {:else if page.startsWith('scheduler')}
            {#if page !== 'scheduler/schedules'}<SchedulerTasks {model} {t} run={runTask} />{/if}
            {#if page !== 'scheduler/tasks'}<SchedulesForm {...formProps('schedules')} />{/if}
            {#if page !== 'scheduler/tasks' && page !== 'scheduler/schedules'}<WrappedPeriodForm {...formProps('wrapped')} />{/if}
          {/if}
        {/if}
      {/key}
    {/if}
  </div>
</section>
