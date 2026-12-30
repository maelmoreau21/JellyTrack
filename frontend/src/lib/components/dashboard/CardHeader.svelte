<script lang="ts">
  let { title, subtitle }: { title: string; subtitle: string } = $props();
</script>

<div class="card-header">
  <div class="card-title-group">
    <div class="card-title">{title}</div>
    <div class="card-subtitle">{subtitle}</div>
  </div>
</div>
