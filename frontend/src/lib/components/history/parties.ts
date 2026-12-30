// Watch parties: the same media started by several people within five minutes.
import type { PlaybackItem } from '../playback/types';

const MAXIMUM_GAP_MS = 300000;
const startedAt = (item: PlaybackItem) => Date.parse(item.startedAt || '');

/** Banner text by row number: each party is announced above its first row. */
export function partyBanners(items: readonly PlaybackItem[], describe: (title: string, names: string) => string): Map<number, string> {
  const byMedia = new Map<string, PlaybackItem[]>();
  for (const item of items) {
    const key = item.serverId + ':' + item.mediaId;
    byMedia.set(key, [...(byMedia.get(key) || []), item]);
  }

  const partyOf = new Map<string, string>();
  for (const list of byMedia.values()) {
    list.sort((a, b) => startedAt(a) - startedAt(b));
    let start = 0;
    for (let i = 1; i <= list.length; i++) {
      if (i < list.length && !(startedAt(list[i]!) - startedAt(list[i - 1]!) > MAXIMUM_GAP_MS)) continue;
      const cluster = list.slice(start, i);
      if (new Set(cluster.map(item => item.userId)).size >= 2) {
        const party = cluster.map(item => item.id).join(':');
        for (const item of cluster) partyOf.set(item.id, party);
      }
      start = i;
    }
  }

  const banners = new Map<number, string>();
  const announced = new Set<string>();
  items.forEach((item, index) => {
    const party = partyOf.get(item.id);
    if (!party || announced.has(party)) return;
    announced.add(party);
    const names = items.filter(entry => partyOf.get(entry.id) === party).map(entry => entry.username).filter(Boolean);
    banners.set(index, describe(item.title ?? '', names.join(', ')));
  });
  return banners;
}
