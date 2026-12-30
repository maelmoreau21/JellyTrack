<script lang="ts">
  // Playback method as a coloured badge, explained by its tooltip.
  import type { App } from '../../runtime/app';
  import Badge from './Badge.svelte';
  import { playMethod, type ConvertedMedia } from './method';

  let { app, method, media, base = 'badge', note = '', class: className = '' }: {
    app: App;
    method: string | null | undefined;
    media?: ConvertedMedia;
    /** `profile-badge` for the profile page, whose tones have their own classes. */
    base?: 'badge' | 'profile-badge';
    /** Added below the explanation. */
    note?: string;
    class?: string;
  } = $props();

  const shown = $derived(playMethod(app.I18n.t, method, media));
  const tone = $derived(base === 'badge' ? `badge-${shown.tone || 'secondary'}` : shown.tone && `profile-${shown.tone}`);
</script>

<Badge {base} text={shown.label} kind="{tone} {className}" title={[shown.hint, note].filter(Boolean).join('\n')} />
