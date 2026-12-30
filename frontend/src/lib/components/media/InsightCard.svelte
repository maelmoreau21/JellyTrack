<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import type { IconName } from './icons';
  import type { MediaServices } from './services';

  let { s, kind, icon, title, description, badge, children }: {
    s: MediaServices;
    kind: 'binge' | 'smart';
    icon: IconName;
    title: string;
    description: string;
    badge: string;
    children: Snippet;
  } = $props();
</script>

<section class="card mr-section mr-insight-card mr-insight-{kind}">
  <header>
    <div>
      <h2><Icon name={icon} />{s.t(title)}</h2>
      <p>{s.t(description)}</p>
    </div>
    <span class="badge">{s.t(badge)}</span>
  </header>
  {@render children()}
</section>
