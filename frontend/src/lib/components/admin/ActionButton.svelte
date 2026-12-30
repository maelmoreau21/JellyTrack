<script lang="ts">
  import { glyph } from './icons';

  let { action, label, icon, disabled = false, onclick }: {
    action: string;
    label: string;
    icon?: string;
    disabled?: boolean;
    onclick: () => unknown;
  } = $props();
</script>

<button type="button" class="btn btn-secondary btn-sm" data-ar-action={action} {disabled} onclick={() => onclick()}>{#if icon}{@html glyph(icon)}{/if}{label}</button>
