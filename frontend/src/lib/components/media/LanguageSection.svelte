<script lang="ts">
  // Share of plays by audio or subtitle language.
  import Empty from './Empty.svelte';
  import Section from './Section.svelte';
  import type { MediaServices } from './services';
  import type { LanguageCount, MediaDetail } from './types';

  let { s, title, kind, item }: {
    s: MediaServices;
    title: string;
    kind: 'audioDistribution' | 'subtitleDistribution';
    item: MediaDetail;
  } = $props();

  const subtitles = $derived(kind === 'subtitleDistribution');
  const share = (count: unknown) => Math.min(100, Math.round(Number(count || 0) / Math.max(1, Number(item.totalPlays || 0)) * 100));

  function languageName(row: LanguageCount) {
    const language = row.language || s.t(subtitles ? 'mediaProfile.none' : 'unknown');
    return row.codec ? `${language} (${row.codec})` : language;
  }
</script>

<Section {s} {title}>
  <div class="mr-language-list mr-language-{kind}">
    {#each item[kind] || [] as row}
      <div class="mr-language-row">
        <span>{languageName(row)}</span>
        <div>
          <span class="mr-language-track"><i style:width="{share(row.count)}%"></i></span>
          <strong>{s.count(row.count)}</strong>
        </div>
      </div>
    {:else}
      <Empty {s} message={subtitles ? 'mediaProfile.none' : 'mediaProfile.noDataSmall'} />
    {/each}
  </div>
</Section>
