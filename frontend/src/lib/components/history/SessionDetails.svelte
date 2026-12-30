<script lang="ts">
  // Content of the dialog opened from a row.
  import type { App } from '../../runtime/app';
  import type { ColumnKey } from '../playback/columns';
  import { playMethod } from '../playback/method';
  import type { PlaybackItem } from '../playback/types';
  import HistoryTimeline from './HistoryTimeline.svelte';

  let { app, item, labels }: { app: App; item: PlaybackItem; labels: Record<ColumnKey, string> } = $props();

  const t = (key: string) => String(app.I18n.t(key));
  const method = $derived(playMethod(app.I18n.t, item.eventSource === 'download' ? 'Download' : item.playMethod, item));
  const fields = $derived<[label: string, value: string | null | undefined][]>([
    [labels.startedAt, app.Utils.formatDateTime(item.startedAt)],
    [labels.endedAt, item.endedAt && app.Utils.formatDateTime(item.endedAt)],
    [labels.duration, app.Utils.formatMs(item.durationMs)],
    [labels.status, [method.label, method.hint].filter(Boolean).join(' · ')],
    [labels.ip, item.ipAddress],
    [labels.country, item.country],
    [labels.resolution, item.resolution],
  ]);
</script>

<p class="history-session-subtitle">{item.mediaSubtitle || ''}</p>
<p class="text-muted-foreground">{item.username || '—'} - {item.clientName || t('logs.unknown')}</p>
<HistoryTimeline {app} {item} inDialog />
<details class="history-session-more">
  <summary>{t('common.details')}</summary>
  <dl class="history-session-fields">
    {#each fields as [label, value]}
      <dt>{label}</dt>
      <dd>{value || '—'}</dd>
    {/each}
  </dl>
</details>
