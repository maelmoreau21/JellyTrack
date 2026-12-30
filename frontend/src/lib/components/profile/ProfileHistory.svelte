<script lang="ts">
  // Card with every playback of the user.
  import type { App } from '../../runtime/app';
  import PlaybackTable from '../playback/PlaybackTable.svelte';
  import type { ColumnKey } from '../playback/columns';
  import type { PlaybackItem } from '../playback/types';
  import ProfileCard from './ProfileCard.svelte';
  import ProfileCell from './ProfileCell.svelte';
  import ProfileFilters from './ProfileFilters.svelte';
  import ProfilePagination from './ProfilePagination.svelte';
  import ProfileTimeline from './ProfileTimeline.svelte';
  import { MINIMUM_WIDTH, type ProfileHistoryModel } from './profile-history.svelte';

  let { app, model }: { app: App; model: ProfileHistoryModel } = $props();

  const t = (key: string) => model.t(key);
  const view = $derived(model.view);
  const description = $derived(view.empty
    ? t('userProfile.noHistory')
    : `${t('userProfile.aggregatedDesc')} — ${app.I18n.tn('count.plays', view.total)}`);
</script>

{#snippet cell(column: ColumnKey, item: PlaybackItem, row: { index: number; expanded: boolean; toggle: () => void })}
  <ProfileCell {app} {model} {column} {item} {...row} />
{/snippet}

{#snippet details(item: PlaybackItem)}
  <ProfileTimeline {app} {item} />
{/snippet}

<ProfileCard title={t('userProfile.playbackHistory')} {description} class="profile-history-card">
  <div id="profile-history" aria-busy={model.loading || undefined}>
    {#key view}
      {#if !view.empty}
        <ProfileFilters {model} {view} />
        <div class="profile-history-table">
          <PlaybackTable
            prefix="profile"
            columns={view.columns}
            labels={model.labels}
            bind:widths={model.widths}
            minimumWidth={MINIMUM_WIDTH}
            items={view.items}
            emptyText={t('logs.noResults')}
            rowLabel={item => t('common.details') + ': ' + (item.title || '—')}
            {cell}
            {details}
            onopen={item => { model.session = item; }}
            onmove={(dragged, target) => model.moveColumn(dragged, target)}
            onresized={() => model.resized()}
          />
        </div>
        <ProfilePagination {model} {view} />
      {/if}
    {/key}
  </div>
</ProfileCard>
