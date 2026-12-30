<script lang="ts" generics="Key extends string">
  // Tab list with the arrow, Home and End keys.
  import Badge from './Badge.svelte';
  import type { Tone } from './context';
  import { glyph } from './icons';

  interface Tab { key: Key; label: string; icon: string; count?: number; tone?: Tone }

  let { name, tabs, selected, onselect }: {
    name: string;
    tabs: Tab[];
    selected: Key;
    onselect: (key: Key) => void;
  } = $props();

  function keydown(event: KeyboardEvent, index: number) {
    const target = {
      Home: 0,
      End: tabs.length - 1,
      ArrowRight: (index + 1) % tabs.length,
      ArrowLeft: (index - 1 + tabs.length) % tabs.length,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    onselect(tabs[target]!.key);
  }
</script>

<div class="ar-tabs" role="tablist">
  {#each tabs as { key, label, icon, count, tone }, index (key)}
    <button
      role="tab"
      type="button"
      id="ar-{name}-{key}"
      aria-controls="ar-{name}-panel"
      aria-selected={selected === key}
      tabindex={selected === key ? 0 : -1}
      data-ar-tab="{name}:{key}"
      onclick={() => onselect(key)}
      onkeydown={event => keydown(event, index)}
    >{@html glyph(icon)}{label}{#if count !== undefined}<Badge value={count} {tone} />{/if}</button>
  {/each}
</div>
