<script lang="ts">
  import { untrack } from 'svelte';
  import Field from './Field.svelte';
  import { numeric, type FormProps } from './operations';
  import SaveFooter from './SaveFooter.svelte';
  import SettingsCard from './SettingsCard.svelte';
  import Toggle from './Toggle.svelte';

  let { model, t, saveLabel, submitting, onsave }: FormProps = $props();
  const s = (key: string) => t('settings.' + key);

  const conditions = [['ALL', 'notifAll'], ['TRANSCODE_ONLY', 'notifTranscode'], ['NEW_IP_ONLY', 'notifNewIp']] as const;
  const accesses = [['admins', 'newsletterAccessAdmins'], ['view', 'newsletterAccessView'], ['post', 'newsletterAccessPost']] as const;
  // An unknown saved value shows the first choice.
  const known = (choices: readonly (readonly [string, string])[], value: string | null | undefined) =>
    choices.find(([choice]) => choice === value)?.[0] ?? choices[0]![0];

  const form = $state(untrack(() => ({
    enabled: Boolean(model.discordAlertsEnabled),
    webhookUrl: model.discordWebhookUrl || '',
    condition: known(conditions, model.discordAlertCondition),
    maxTranscodes: numeric(model.maxConcurrentTranscodes ?? 0),
    newsletterAccess: known(accesses, model.newsletterAccess),
  })));

  function submit(event: SubmitEvent) {
    event.preventDefault();
    onsave({
      discordAlertsEnabled: form.enabled,
      discordWebhookUrl: form.webhookUrl.trim(),
      discordAlertCondition: form.condition,
      maxConcurrentTranscodes: Number(form.maxTranscodes),
      newsletterAccess: form.newsletterAccess,
    });
  }
</script>

<SettingsCard title={s('notifications')} description={s('notificationsDesc')}>
  <form data-form="notifications" onsubmit={submit}>
    <Toggle name="discordAlertsEnabled" label={s('enableDiscord')} hint={s('enableDiscordDesc')} bind:checked={form.enabled} />
    <div class="settings-notification-fields" hidden={!form.enabled}>
      <Field label={s('discordWebhookUrl')}>
        <div class="settings-input-wrap"><input class="form-input" name="discordWebhookUrl" type="url" placeholder="https://discord.com/api/webhooks/…" disabled={!form.enabled} bind:value={form.webhookUrl}></div>
      </Field>
      <Field label={s('notifConditions')}>
        <select class="form-input" name="discordAlertCondition" disabled={!form.enabled} bind:value={form.condition}>
          {#each conditions as [value, label] (value)}
            <option {value}>{s(label)}</option>
          {/each}
        </select>
      </Field>
      <Field label={s('maxConcurrentTranscodesTitle')} hint={s('maxConcurrentTranscodesDesc')}>
        <div class="settings-input-wrap"><input class="form-input" name="maxConcurrentTranscodes" type="number" min="0" placeholder="" disabled={!form.enabled} bind:value={form.maxTranscodes}></div>
      </Field>
    </div>
    <Field label={s('newsletterAccess')} hint={s('newsletterAccessDesc')}>
      <select class="form-input" name="newsletterAccess" bind:value={form.newsletterAccess}>
        {#each accesses as [value, label] (value)}
          <option {value}>{s(label)}</option>
        {/each}
      </select>
    </Field>
    <SaveFooter label={saveLabel || s('saveSettings')} {submitting} />
  </form>
</SettingsCard>
