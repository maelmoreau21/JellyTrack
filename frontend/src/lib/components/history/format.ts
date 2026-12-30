import type { PlaybackItem } from '../playback/types';

/** Position in a media as `MM:SS`, or `H:MM:SS` from one hour. */
export function stamp(milliseconds: number): string {
  const seconds = Math.floor(Math.max(0, milliseconds) / 1000);
  const hours = Math.floor(seconds / 3600);
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${hours ? hours + ':' : ''}${pad(Math.floor(seconds / 60) % 60)}:${pad(seconds % 60)}`;
}

export function mediaLink(item: PlaybackItem): string {
  const server = item.serverId ? '?serverId=' + encodeURIComponent(item.serverId) : '';
  return '/media/' + encodeURIComponent(String(item.mediaId || item.jellyfinMediaId)) + server;
}
