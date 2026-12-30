<script lang="ts">
  // Titled card used by the analysis, artist and detail pages.
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import { sectionIcons, type IconName } from './icons';
  import type { MediaServices } from './services';

  let { s, title, description = '', count = undefined, icon = undefined, award = false, extraClass = '', children }: {
    s: MediaServices;
    title: string;
    /** Already translated. */
    description?: string;
    /** Value of `{count}` in the title. */
    count?: number;
    icon?: IconName;
    award?: boolean;
    extraClass?: string;
    children: Snippet;
  } = $props();

  const glyph = $derived(icon ?? sectionIcons[title]);
</script>

<section class={['card mr-section', extraClass]}>
  <div class="mr-section-heading">
    <h2>{#if glyph}<Icon name={glyph} />{/if}{s.t(title, count === undefined ? {} : { count })}</h2>
    {#if award}<span class="mr-ranking-award"><Icon name="award" /></span>{/if}
    {#if description}<p>{description}</p>{/if}
  </div>
  {@render children()}
</section>
