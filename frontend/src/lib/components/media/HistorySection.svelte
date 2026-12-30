<script lang="ts">
  // Sessions of this media, page by page. A date opens the session.
  import MethodBadge from '../playback/MethodBadge.svelte';
  import MediaTable from './MediaTable.svelte';
  import Pager from './Pager.svelte';
  import Section from './Section.svelte';
  import type { MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, item, music, onsession }: { s: MediaServices; item: MediaDetail; music: boolean; onsession: (id: string) => void } = $props();

  const columns = $derived<[string, string?][]>([
    ['mediaProfile.colUser'],
    ['mediaProfile.colDate'],
    ['mediaProfile.colMethod', 'mr-md'],
    ['mediaProfile.colAudio'],
    ...(music ? [] : [['mediaProfile.colSubtitles', 'mr-lg'] as [string, string]]),
    ['mediaProfile.colPauses', 'mr-md'],
    ['mediaProfile.colJumps', 'mr-lg'],
    ['mediaProfile.colReplays', 'mr-xl'],
    ['mediaProfile.colMaxSpeed', 'mr-xl'],
    ['mediaProfile.colDuration'],
  ]);
</script>

<Section {s} title="mediaProfile.detailedHistory" description={s.tn('count.plays', item.totalPlays)}>
  <MediaTable {s} {columns} rows={item.history || []}>
    {#snippet row(session)}
      <tr>
        <td><a data-link href={s.profileLink(session)}>{session.username || s.t('unknown')}</a></td>
        <td class="mr-date"><button type="button" class="mr-person-inline" data-session-detail={session.id} onclick={() => onsession(session.id)}>{s.date(session.startedAt)}</button></td>
        <td class="mr-md"><MethodBadge app={s.app} method={session.playMethod} media={{ type: item.type }} /></td>
        <td>{session.audioLanguage || s.t('unknown')}{session.audioCodec ? ` (${session.audioCodec})` : ''}</td>
        {#if !music}<td class="mr-lg">{session.subtitleLanguage || s.t('mediaProfile.none')}</td>{/if}
        <td class="mr-md">{s.count(session.pauseCount)}</td>
        <td class="mr-lg">{s.count(session.seekCount)}</td>
        <td class="mr-xl">{s.count(session.rewatchCount)}</td>
        <td class="mr-xl">{session.maxPlaybackRate ? `${session.maxPlaybackRate}×` : '—'}</td>
        <td>{s.ms(session.durationMs)}</td>
      </tr>
    {/snippet}
  </MediaTable>
  <Pager {s} page={item.historyPage} pages={item.historyPages} parameter="historyPage" />
</Section>
