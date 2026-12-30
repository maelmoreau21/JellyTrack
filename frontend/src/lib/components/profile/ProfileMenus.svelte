<script lang="ts">
  // Menus of the history card: saved filters and visible columns.
  import type { App } from '../../runtime/app';
  import ColumnOptions from '../playback/ColumnOptions.svelte';
  import ProfilePopover from './ProfilePopover.svelte';
  import ProfileSavedFilters from './ProfileSavedFilters.svelte';
  import { DEFAULT_COLUMNS, type ProfileHistoryModel } from './profile-history.svelte';

  let { app, model }: { app: App; model: ProfileHistoryModel } = $props();

  const close = () => model.closeMenu();

  function openSaved(path: string | null) {
    close();
    if (path) void app.Router.navigate(path);
  }
  function resetColumns() {
    model.setColumns([...DEFAULT_COLUMNS]);
    close();
  }
</script>

{#key model.menu}
  {#if model.menu?.kind === 'columns'}
    <ProfilePopover anchorId="profile-columns" label={model.t('logs.columns')} class="profile-columns-popover" onclose={close}>
      <ColumnOptions class="profile-column-options" columns={model.columns} labels={model.labels} onchange={columns => model.setColumns(columns)} />
      <button type="button" class="btn btn-secondary profile-default-columns" onclick={resetColumns}>{model.t('common.reset')}</button>
    </ProfilePopover>
  {:else if model.menu?.kind === 'saved'}
    <ProfilePopover anchorId="profile-saved-filters" label={model.t('common.savedFilters')} class="profile-saved-popover" onclose={close}>
      <ProfileSavedFilters t={model.t} params={model.params} onopen={openSaved} />
    </ProfilePopover>
  {/if}
{/key}
