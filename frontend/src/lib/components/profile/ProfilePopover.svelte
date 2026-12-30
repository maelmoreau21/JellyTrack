<script lang="ts">
  // Small panel attached to a button. It follows the button and closes on Escape or an outside press.
  import { onMount, type Snippet } from 'svelte';

  let { anchorId, label, class: className, onclose, children }: {
    /** The button is found by its id: a redraw of the card replaces it while the panel stays open. */
    anchorId: string;
    label: string;
    class: string;
    onclose: () => void;
    children: Snippet;
  } = $props();

  const EDGE = 8;
  const GAP = 6;
  let panel: HTMLElement;
  let place = $state.raw<{ left: number; top: number }>();
  const anchor = () => document.getElementById(anchorId);

  function follow() {
    const button = anchor()?.getBoundingClientRect();
    if (!button) return;
    const { offsetWidth: width, offsetHeight: height } = panel;
    const above = button.bottom + height + GAP + EDGE > innerHeight;
    place = {
      left: Math.max(EDGE, Math.min(innerWidth - width - EDGE, button.right - width)),
      top: Math.max(EDGE, above ? button.top - height - GAP : button.bottom + GAP),
    };
  }
  onMount(follow);

  function pressOutside(event: PointerEvent) {
    const target = event.target as Node;
    if (!panel.contains(target) && !anchor()?.contains(target)) onclose();
  }
  function pressKey(event: KeyboardEvent) {
    if (event.key !== 'Escape') return;
    onclose();
    anchor()?.focus();
  }
</script>

<svelte:window onresize={follow} />
<svelte:document onpointerdown={pressOutside} onkeydown={pressKey} onscrollcapture={follow} />

<!-- svelte-ignore a11y_interactive_supports_focus -->
<div bind:this={panel} class="profile-popover {className}" role="dialog" aria-label={label} style:left={place && `${place.left}px`} style:top={place && `${place.top}px`}>
  {@render children()}
</div>
