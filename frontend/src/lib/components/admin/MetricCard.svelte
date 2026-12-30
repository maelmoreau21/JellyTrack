<script lang="ts">
  import type { Tone } from './context';
  import { glyph } from './icons';

  let { title, value, help = '', tone = '', icon }: {
    title: string;
    value: string | number;
    help?: string;
    tone?: Tone;
    icon?: string;
  } = $props();

  const toneIcons: Partial<Record<Tone, string>> = { 'ar-green': 'shield', 'ar-red': 'shield', 'ar-cyan': 'drive', 'ar-amber': 'heartCrack' };
</script>

<article class="ar-metric {tone}">
  <div class="ar-metric-head"><h3>{title}</h3>{@html glyph(icon || toneIcons[tone] || 'radioTower')}</div>
  <div class="ar-metric-body">
    <strong>{#if tone === 'ar-green'}{@html glyph('shieldCheck')}{/if}{value}</strong>
    <p>{help}</p>
  </div>
</article>
