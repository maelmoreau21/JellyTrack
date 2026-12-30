<script lang="ts">
  import Empty from './Empty.svelte';
  import Icon from './Icon.svelte';
  import MediaImage from './MediaImage.svelte';
  import Section from './Section.svelte';
  import type { IconName } from './icons';
  import type { MediaServices } from './services';
  import type { MediaRef, RankedRow } from './types';

  let { s, kind, title, description, icon, rows, people = false }: {
    s: MediaServices;
    kind: string;
    title: string;
    description: string;
    icon: IconName;
    rows: RankedRow[];
    /** Rows are people or studios: they have no image and open a search. */
    people?: boolean;
  } = $props();
</script>

<Section {s} {title} {description} {icon} award extraClass="mr-ranking-card mr-ranking-{kind}">
  {#if rows.length}
    <ol class="mr-ranking">
      {#each rows as row, index}
        <li>
          <span class="mr-rank">#{index + 1}</span>
          {#if !people}<MediaImage {s} src={s.image(row, 'Primary', 100)} alt={row.title ?? ''} loading="lazy" silent />{/if}
          <a data-link href={people ? s.link('/media/all', { q: row.name }) : s.mediaLink(row as MediaRef)}>{row.title || row.name}</a>
          <span>
            <strong><Icon name="play" />{s.tn('count.plays', row.plays)}</strong>
            <small><Icon name="clock" />{s.hours(row.watchTimeMs)}</small>
          </span>
        </li>
      {/each}
    </ol>
  {:else}
    <Empty {s} message="media.noPlays" />
  {/if}
</Section>
