<script lang="ts">
  let { label, submitting }: { label: string; submitting: boolean } = $props();
</script>

<div class="settings-footer"><button type="submit" class="btn btn-primary" disabled={submitting}>{label}</button></div>
