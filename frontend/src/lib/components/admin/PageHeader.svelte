<script lang="ts">
  import { glyph } from './icons';

  let { title, help = '', icon = '' }: { title: string; help?: string; icon?: string } = $props();
</script>

<header class="ar-header">
  <span class="ar-header-icon">{#if icon}{@html glyph(icon)}{/if}</span>
  <div>
    <h1>{title}</h1>
    {#if help}<p>{help}</p>{/if}
  </div>
</header>
