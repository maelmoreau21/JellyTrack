<script lang="ts">
  // Everything measured about one media: totals, behaviour, viewers, timelines and sessions.
  import { untrack } from 'svelte';
  import BehaviorSection from './BehaviorSection.svelte';
  import CompletionSection from './CompletionSection.svelte';
  import CountersSection from './CountersSection.svelte';
  import DetailDialogs from './DetailDialogs.svelte';
  import HistorySection from './HistorySection.svelte';
  import Icon from './Icon.svelte';
  import LanguageSection from './LanguageSection.svelte';
  import Section from './Section.svelte';
  import Stat from './Stat.svelte';
  import TimelineSection from './TimelineSection.svelte';
  import ViewersSection from './ViewersSection.svelte';
  import { isMusic, telemetryFields } from './detail';
  import type { MediaServices } from './services';
  import type { Marker, MediaDetail } from './types';

  let { s, item, markers }: { s: MediaServices; item: MediaDetail; markers?: Marker[] | null } = $props();

  const music = $derived(isMusic(item.type));
  const fields = $derived(telemetryFields(music));
  const total = (field: string) => (item as unknown as Record<string, unknown>)[field];
  const highest = $derived(Math.max(1, ...fields.map(({ field }) => Number(total(field)) || 0)));
  let dialogs: DetailDialogs;

  // A chart or timeline click opens a session only when its button is on the page.
  const history = new Set(untrack(() => (item.history || []).map(session => session.id)));
</script>

<div class={['mr-stats', music ? 'mr-stats-four' : 'mr-stats-three']}>
  <Stat {s} label="mediaProfile.totalTime" value={s.hours(item.totalDurationMs)} note={s.t('mediaProfile.cumulated')} icon="clock" />
  <Stat {s} label="mediaProfile.viewsTitle" value={s.count(item.totalPlays)} note={s.t('mediaProfile.uniqueSessions')} icon="eye" />
  <Stat {s} label="mediaProfile.avgDuration" value={s.ms(item.totalPlays ? Number(item.totalDurationMs) / item.totalPlays : 0)} note={s.t('mediaProfile.perSession')} icon="timer" />
  {#if music}<Stat {s} label="mediaProfile.pauses" value={s.count(total('pauseCount'))} />{/if}
</div>
{#if !music}
  <Section {s} title="mediaProfile.telemetrySummary" description={s.t('mediaProfile.telemetryDesc')}>
    <div class="mr-telemetry-summary">
      {#each fields as { field, title, icon } (field)}
        <div>
          <span><Icon name={icon} />{s.t(title)}</span>
          <strong>{s.count(total(field))}</strong>
          <meter min="0" max={highest} value={Number(total(field)) || 0}></meter>
        </div>
      {/each}
    </div>
  </Section>
{/if}
<BehaviorSection {s} {item} />
<div class="mr-viewer-language-grid">
  <ViewersSection {s} viewers={item.viewers || []} />
  <LanguageSection {s} title="mediaProfile.audioLanguages" kind="audioDistribution" {item} />
  {#if !music}<LanguageSection {s} title="mediaProfile.subtitlesTitle" kind="subtitleDistribution" {item} />{/if}
</div>
{#if Number(item.durationMs) > 0}<CompletionSection {s} {item} {markers} />{/if}
<TimelineSection {s} {item} inHistory={id => history.has(id)} onevents={ids => dialogs.openEvents(ids)} onmarks={events => dialogs.openMarks(events)} onsession={id => dialogs.openSession(id)} />
{#if item.counterTimeline?.length}<CountersSection {s} rows={item.counterTimeline} {fields} {music} />{/if}
<HistorySection {s} {item} {music} onsession={id => dialogs.openSession(id)} />
<DetailDialogs bind:this={dialogs} {s} {item} {fields} />
