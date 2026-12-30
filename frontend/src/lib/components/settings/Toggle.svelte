<script lang="ts">
  let { name, label, hint, checked = $bindable() }: { name: string; label: string; hint: string; checked: boolean } = $props();
</script>

<label class="settings-switch-row">
  <span><strong>{label}</strong><small class="settings-help">{hint}</small></span>
  <input class="settings-switch" type="checkbox" role="switch" {name} bind:checked>
</label>
