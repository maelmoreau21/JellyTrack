<script lang="ts">
  import { untrack } from 'svelte';
  import Field from './Field.svelte';
  import { clamp, numeric, type FormProps } from './operations';
  import SaveFooter from './SaveFooter.svelte';
  import SettingsCard from './SettingsCard.svelte';
  import Toggle from './Toggle.svelte';

  let { model, t, saveLabel, submitting, onsave }: FormProps = $props();
  const s = (key: string) => t('settings.' + key);

  const form = $state(untrack(() => ({
    periodEnabled: model.wrappedPeriodEnabled !== false,
    visible: model.wrappedVisible !== false,
    dates: {
      wrappedStartMonth: numeric(model.wrappedStartMonth || 12),
      wrappedStartDay: numeric(model.wrappedStartDay || 1),
      wrappedEndMonth: numeric(model.wrappedEndMonth || 1),
      wrappedEndDay: numeric(model.wrappedEndDay || 31),
    },
  })));

  function submit(event: SubmitEvent) {
    event.preventDefault();
    const { dates } = form;
    onsave({
      wrappedVisible: form.visible,
      wrappedPeriodEnabled: form.periodEnabled,
      wrappedStartMonth: clamp(dates.wrappedStartMonth, 1, 12),
      wrappedStartDay: clamp(dates.wrappedStartDay, 1, 31),
      wrappedEndMonth: clamp(dates.wrappedEndMonth, 1, 12),
      wrappedEndDay: clamp(dates.wrappedEndDay, 1, 31),
    });
  }
</script>

{#snippet numberField(name: keyof typeof form.dates, label: string, max: number)}
  <Field {label}>
    <div class="settings-input-wrap"><input class="form-input" {name} type="number" min="1" {max} placeholder="" bind:value={form.dates[name]}></div>
  </Field>
{/snippet}

<SettingsCard title={s('wrappedPeriod')} description={s('wrappedPeriodDesc')}>
  <form data-form="wrapped" onsubmit={submit}>
    <Toggle name="wrappedPeriodEnabled" label={s('autoAvailability')} hint={s('autoAvailabilityDesc')} bind:checked={form.periodEnabled} />
    <div class="settings-grid two settings-wrapped-fields" hidden={!form.periodEnabled}>
      {#each ['Start', 'End'] as const as position (position)}
        <fieldset class="settings-nested">
          <legend>{s('wrapped' + position)}</legend>
          <div class="settings-grid two">
            {@render numberField(`wrapped${position}Month`, s('month'), 12)}
            {@render numberField(`wrapped${position}Day`, s('day'), 31)}
          </div>
        </fieldset>
      {/each}
    </div>
    <Toggle name="wrappedVisible" label={s('wrappedVisibilityLabel')} hint={s('wrappedVisibilityDesc')} bind:checked={form.visible} />
    <SaveFooter label={saveLabel || s('saveSettings')} {submitting} />
  </form>
</SettingsCard>
