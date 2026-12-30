<script lang="ts">
  // Load and health of the Jellyfin servers, side by side.
  import { percent } from '../../runtime/styles';
  import Badge from './Badge.svelte';
  import { bitrate, number, type Admin, type Tone } from './context';
  import DataTable from './DataTable.svelte';
  import { glyph } from './icons';
  import MetricCard from './MetricCard.svelte';
  import type { CompareResponse, CompareServer, InventoryServer } from './types';

  let { admin, data }: { admin: Admin; data: CompareResponse } = $props();
  const { t, tn, hours } = $derived(admin);

  const selected = $derived(data.selectedServerIds || []);
  const selectable = $derived(data.selectableServers || []);
  const servers = $derived(data.servers || []);
  const totals = $derived(data.totals || {});
  const busiest = $derived(Math.max(1, ...servers.map(server => number(server.activeStreams))));
  const scope = $derived(selected.length ? selectable.filter(server => selected.includes(server.id)).map(server => server.name).join(', ') : t('common.allServers'));

  function heartbeat(gap: number | null | undefined): { label: string; tone: Tone; age: string } {
    if (gap == null) return { label: 'N/A', tone: '', age: '' };
    const format = new Intl.RelativeTimeFormat(admin.locale, { style: 'short' });
    const age = gap < 60 ? format.format(-gap, 'second')
      : gap < 3600 ? format.format(-Math.floor(gap / 60), 'minute')
        : format.format(-Math.floor(gap / 3600), 'hour');
    if (gap <= 120) return { label: t('ui.healthy'), tone: 'ar-green', age };
    return gap <= 600 ? { label: t('ui.late'), tone: 'ar-amber', age } : { label: t('ui.noSignal'), tone: 'ar-red', age };
  }

  // The scope is remembered in this browser and sent to the server with a cookie.
  function select(id: string) {
    const next = id === 'all' ? [] : selected.includes(id) ? selected.filter(other => other !== id) : [...selected, id];
    const value = next.join(',');
    const params = new URLSearchParams(location.search);
    params.set('servers', value);
    try {
      if (value) localStorage.setItem('jellytrack:server-scope', value);
      else localStorage.removeItem('jellytrack:server-scope');
    } catch {
      // The address and the cookie still carry the scope.
    }
    document.cookie = `jellytrack_server_scope=${encodeURIComponent(value)}; path=/; max-age=31536000; samesite=lax`;
    void admin.app.Router.navigate(location.pathname + '?' + params);
  }
</script>

{#snippet serverRow(server: CompareServer)}
  {const load = $derived(Math.round(number(server.activeStreams) / busiest * 100))}
  {const signal = $derived(heartbeat(server.heartbeatGapSec))}
  <td>
    <strong>{server.name}</strong>
    <div class="ar-progress"><span style:width={percent(load)}></span></div>
    <small>{t('ui.loadIndex', { percent: load })}</small>
  </td>
  <td>{number(server.activeStreams)}</td>
  <td>{number(server.transcodes)}{#if number(server.staleStreams) > 0}<small>{t('ui.staleCount', { count: number(server.staleStreams) })}</small>{/if}</td>
  <td>{bitrate(server.avgBitrateKbps)}</td>
  <td>{number(server.plays24h)}<small>{hours(server.watchHours24h)}</small></td>
  <td><Badge value={signal.label} tone={signal.tone} /><small>{signal.age}</small></td>
  <td><strong>{number(server.healthScore)}</strong></td>
{/snippet}

{#snippet inventoryRow(server: InventoryServer)}
  <td>{server.name}</td>
  <td>{server.url}</td>
  <td><Badge value={t(server.isActive ? 'common.active' : 'ui.inactive')} tone={server.isActive ? 'ar-green' : ''} /></td>
  <td>{number(server.mediaCount)}</td>
  <td>{number(server.userCount)}</td>
  <td>{number(server.playsCount)}</td>
  <td>{number(server.activeStreams)}</td>
  <td>{hours(number(server.totalWatchMs) / 3600000)}</td>
{/snippet}

{#if !data.multiServerEnabled}
  <section class="ar-panel">
    <header><h1>{t('dashboard.multiServerComparator.title')}</h1><p>{t('dashboard.multiServerComparator.disabled')}</p></header>
  </section>
{:else}
  <header class="ar-compare-heading">
    <h1>{@html glyph('server')}{t('dashboard.multiServerComparator.title')}</h1>
    <p>{t('dashboard.multiServerComparator.desc')}</p>
  </header>
  <div class="ar-scope">
    <span>{t('dashboard.serverScope')}</span>
    <button data-ar-server="all" aria-pressed={!selected.length} onclick={() => select('all')}>{@html glyph('filter')}{t('common.allServers')}</button>
    {#each selectable as server}
      <button data-ar-server={server.id} aria-pressed={selected.includes(server.id)} onclick={() => select(server.id)}>{@html glyph('server')}{server.name}</button>
    {/each}
  </div>
  <div class="ar-metrics">
    <MetricCard title={t('pluginHealth.activeStreams')} value={totals.activeStreams || 0} help={tn('count.acrossServers', servers.length)} icon="activity" />
    <MetricCard title={t('ui.plays24h')} value={totals.plays24h || 0} help={t('ui.timeWatchedTotal', { time: hours(totals.watchHours24h) })} icon="arrowUpRight" />
    <MetricCard title={t('ui.pluginErrors24h')} value={totals.pluginErrors24h || 0} help={t('ui.pluginEventsRefused')} icon="zap" />
    <MetricCard title={t('dashboard.serverScope')} value={scope} icon="gauge" />
  </div>
  <section class="ar-panel">
    <header><h2>{t('ui.serverRanking')}</h2><p>{t('ui.serverRankingHelp')}</p></header>
    <DataTable
      headers={[t('ui.server'), t('pluginHealth.activeStreams'), t('pluginHealth.transcodes'), t('pluginHealth.avgBitrate'), t('ui.plays24h'), t('ui.pluginSignal'), t('ui.score')]}
      rows={servers}
      row={serverRow}
      empty={t('common.noData')}
    />
  </section>
{/if}
<details class="ar-go-extras">
  <summary>{t('ui.serverInventory')}</summary>
  <div class="ar-panel">
    <DataTable
      headers={[t('charts.server'), 'URL', t('common.active'), t('nav.media'), t('nav.users'), t('ui.playsAllTime'), t('pluginHealth.activeStreams'), t('ui.watchHoursAllTime')]}
      rows={data.inventory || []}
      row={inventoryRow}
      empty={t('common.noData')}
    />
  </div>
</details>
