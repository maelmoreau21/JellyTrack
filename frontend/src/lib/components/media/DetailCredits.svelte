<script lang="ts">
  // Cast with portraits and file versions, known only from the media provider.
  import Icon from './Icon.svelte';
  import MediaImage from './MediaImage.svelte';
  import Section from './Section.svelte';
  import type { MediaServices } from './services';
  import type { MediaDetail } from './types';

  let { s, item, onperson }: { s: MediaServices; item: MediaDetail; onperson: (name: string) => void } = $props();

  const people = $derived(item.metadataAvailable?.peopleRoles ? (item.people || []).slice(0, 24) : []);
  const versions = $derived(item.versions || []);
  // Jobs named by Jellyfin. Another one is shown as it is.
  const JOBS: Record<string, string> = { Actor: 'actor', GuestStar: 'guest', Director: 'director', Writer: 'writer', Producer: 'producer', Composer: 'composer' };
  const job = (type?: string | null) => type && (JOBS[type] ? s.t(`media.jobs.${JOBS[type]}`) : type);
</script>

{#key item}
  {#if people.length}
    <Section {s} title="mediaProfile.cast" description={s.t('mediaProfile.castDesc')} extraClass="mr-cast-section">
      <div class="mr-cast">
        {#each people as person}
          <button type="button" class="mr-cast-person" data-person={person.name} onclick={() => onperson(person.name)}>
            {#if person.id && person.hasImage}
              <MediaImage {s} src={s.image({ id: person.id, serverId: item.serverId }, 'Primary', 200)} alt={person.name} loading="lazy" fallback="person" />
            {:else}
              <span class="mr-image-unavailable" role="img" aria-label={person.name}><Icon name="person" /></span>
            {/if}
            <strong>{person.name}</strong>
            {#if person.role || person.type}<small>{person.role || job(person.type)}</small>{/if}
          </button>
        {/each}
      </div>
    </Section>
  {/if}
  {#if versions.length > 1}
    <Section {s} title="mediaProfile.multiVersionsTitle" count={versions.length} description={s.t('mediaProfile.multiVersionsDesc', { count: versions.length })} extraClass="mr-versions-section">
      <div class="mr-version-grid">
        {#each versions as version}
          <article>
            <header>
              <strong>{version.name}</strong>
              {#if version.container}<span class="badge">{version.container}</span>{/if}
            </header>
            <div>
              {#if version.size}<span>{s.bytes(version.size)}</span>{/if}
              {#if version.video}<span class="badge">{version.video}</span>{/if}
              {#if version.audio}<span class="badge">{version.audio}</span>{/if}
            </div>
          </article>
        {/each}
      </div>
    </Section>
  {/if}
{/key}
