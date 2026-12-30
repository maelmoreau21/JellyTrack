<script lang="ts">
  // Plays started in each hour of the week. A cell opens its sessions.
  import MethodBadge from '../playback/MethodBadge.svelte';
  import CardHeader from './CardHeader.svelte';
  import { useDashboard } from './context';
  import type { DetailSession, GranularData } from './types';

  let { cells }: { cells: NonNullable<GranularData['heatmapData']> } = $props();

  const { app, t, view } = useDashboard();
  const { State, Utils, I18n, API, Toast, Modal, Router } = app;
  const HOURS = Array.from({ length: 24 }, (_, hour) => hour);
  const MONDAY_FIRST = [1, 2, 3, 4, 5, 6, 0];
  const names = Utils.weekdays();
  const days = MONDAY_FIRST.map(weekday => ({ weekday, name: names[weekday] ?? '' }));

  const counts = $derived(new Map(cells.map(cell => [
    `${cell.DayOfWeek ?? cell.day ?? cell.Day}-${cell.Hour ?? cell.hour}`,
    Number(cell.views || cell.value || cell.Views || cell.Value || 0),
  ])));
  const highest = $derived(Math.max(0, ...counts.values()));

  let sessions = $state.raw<DetailSession[]>([]);

  /** Same shades as the yearly calendar: they follow the theme. */
  const shade = (level: number) => level ? `cal-lvl-${level}` : 'u-bg-rgba-148-163-184-0_1';
  const levelOf = (count: number) => count > 0 ? Math.max(1, Math.ceil(count / highest * 4)) : 0;
  const slot = (name: string, hour: number) => `${name} · ${String(hour).padStart(2, '0')}:00`;

  const startTime = (session: DetailSession) => session.startedAt
    ? new Date(session.startedAt).toLocaleTimeString(State.locale, { hour: '2-digit', minute: '2-digit' })
    : '';

  async function showHour(weekday: number, hour: number, name: string, count: number) {
    if (count === 0) return;
    try {
      const detail = await API.getJSON<{ sessions?: DetailSession[] }>(view.attendanceURL(weekday, hour));
      sessions = detail.sessions || [];
      Modal.showAction({
        title: `${slot(name, hour)} · ${I18n.tn('count.plays', count)}`,
        body: hourBody,
        confirmText: t('ui.viewLogs'),
        cancelText: t('ui.close'),
        onConfirm: () => Router.navigate(view.historyURL({ hour: String(hour) })),
      });
    } catch {
      Toast.error(t('ui.theDetailsCouldNotBeLoaded'));
    }
  }

  function clickWithKeyboard(event: KeyboardEvent & { currentTarget: HTMLElement }) {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    event.currentTarget.click();
  }
</script>

{#snippet hourBody()}
  {#if sessions.length}
    <div class="ranking-list u-maxh-360px u-overflow-y-auto">
      {#each sessions as session, index (index)}
        <div class="ranking-item u-p-0_6-0_75 u-round-radius-sm u-bg-nested u-mb-0_4">
          <div class="u-w-28px u-h-28px u-round-999px u-bg-rgba-99-102-241-0_15 u-c-6366f1 u-flex u-items-center u-justify-center u-fw-700 u-fs-0_75 u-shrink-0">{(session.username || '?').charAt(0).toUpperCase()}</div>
          <div class="ranking-name u-flex-1 u-minw-0">
            <div class="u-flex u-items-center u-gap-0_4">
              <span class="u-fw-700">{session.username || t('ui.unknown')}</span>
              <MethodBadge {app} method={session.playMethod} class="u-fs-0_65" />
            </div>
            <div class="u-fs-0_8 u-c-foreground u-mt-0_15 u-overflow-hidden u-ellipsis u-nowrap">{session.mediaTitle || t('ui.media')}</div>
            <div class="u-fs-0_7 u-muted u-mt-0_1">{Utils.formatSeconds((session.durationMin || 0) * 60)} • {session.clientName || t('ui.unknown')} • {startTime(session)}</div>
          </div>
        </div>
      {/each}
    </div>
  {:else}
    <p class="text-muted-foreground text-sm">{t('ui.noSessionInThisTimeSlot')}</p>
  {/if}
{/snippet}

<div class="card attendance-card">
  <CardHeader title={t('granular.attendanceHeatmap')} subtitle={t('granular.attendanceHeatmapDesc')} />
  <div class="attendance-heatmap-container u-p-1">
    <table class="attendance-table">
      <thead>
        <tr>
          <th class="attendance-row-lbl u-w-70px"></th>
          {#each HOURS as hour (hour)}<th class="attendance-th">{hour}h</th>{/each}
        </tr>
      </thead>
      <tbody>
        {#each days as { weekday, name } (weekday)}
          <tr>
            <td class="attendance-row-lbl">{name}</td>
            {#each HOURS as hour (hour)}
              {const count = $derived(counts.get(`${weekday}-${hour}`) || 0)}
              <td
                class="attendance-cell {shade(levelOf(count))}"
                title="{slot(name, hour)} · {I18n.tn('count.plays', count)}"
                tabindex="0"
                role="button"
                data-attendance-day={weekday}
                data-attendance-hour={hour}
                data-attendance-name={name}
                data-attendance-count={count}
                onclick={() => showHour(weekday, hour, name, count)}
                onkeydown={clickWithKeyboard}
              ></td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
    <div class="heatmap-legend u-pt-0_5">
      <span>{t('charts.less')}</span>
      {#each [0, 1, 2, 3, 4] as level (level)}
        <span class="u-inline-block u-w-12px u-h-12px u-round-2px {shade(level)}"></span>
      {/each}
      <span>{t('charts.more')}</span>
    </div>
  </div>
</div>
