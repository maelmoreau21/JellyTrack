<script lang="ts">
  import { untrack } from 'svelte';
  import { clamp, numeric, object, PLANNINGS, schedulerIntervals, type FormProps } from './operations';
  import SaveFooter from './SaveFooter.svelte';
  import SettingsCard from './SettingsCard.svelte';

  let { model, t, saveLabel, submitting, onsave }: FormProps = $props();
  const s = (key: string) => t('settings.' + key);

  const hours = $state(untrack(() => {
    const saved = schedulerIntervals(model);
    return Object.fromEntries(PLANNINGS.map(({ key }) => [key, numeric(saved[key])]));
  }));

  function submit(event: SubmitEvent) {
    event.preventDefault();
    const intervals: Record<string, number> = {
      ...object(model.schedulerIntervals),
      ...Object.fromEntries(PLANNINGS.map(({ key, min, max }) => [key, clamp(hours[key], min, max)])),
    };
    // The full synchronisation runs on whole days.
    if (intervals.fullSyncEveryHours! % 24 !== 0) intervals.fullSyncEveryHours = 48;
    onsave({ schedulerIntervals: intervals }, s('cronSaved'));
  }
</script>

<SettingsCard title={s('saveSchedules')} description={s('schedulerSchedulesDesc') + ' ' + s('schedulerSchedulesExample')}>
  <form data-form="schedules" onsubmit={submit}>
    <div class="settings-planning-rows">
      {#each PLANNINGS as { key, title, hint, min, max, step } (key)}
        <label class="settings-planning-row">
          <span><strong>{s(title)}</strong><small class="settings-help">{s(hint)}</small></span>
          <span class="settings-planning-value"><input class="form-input" type="number" name={key} {min} {max} {step} aria-label={s(title)} bind:value={hours[key]}> h</span>
        </label>
      {/each}
    </div>
    <SaveFooter label={saveLabel || s('saveSettings')} {submitting} />
  </form>
</SettingsCard>
