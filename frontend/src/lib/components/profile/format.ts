import type { PlaybackItem } from '../playback/types';

export const isAudio = (item: PlaybackItem) => /audio|track/i.test(String(item.type));
export const isTranscode = (item: PlaybackItem) => /transcode/i.test(String(item.playMethod));

/** Position in a media as `M:SS`, or `H:MM:SS` from one hour. */
export function clock(milliseconds: unknown): string {
  const seconds = Math.max(0, Math.floor((Number(milliseconds) || 0) / 1000));
  const pad = (value: number) => String(value).padStart(2, '0');
  const minutes = Math.floor(seconds / 60);
  return seconds >= 3600 ? `${Math.floor(minutes / 60)}:${pad(minutes % 60)}:${pad(seconds % 60)}` : `${minutes}:${pad(seconds % 60)}`;
}

/** Common name of a resolution sent as a size or a label. */
export function resolutionName(value: string | null | undefined): string {
  if (!value || value === 'Unknown') return '—';
  if (/3840|4096|2160|4k/i.test(value)) return '4K';
  if (/1920|1080/i.test(value)) return '1080p';
  if (/1280|720/i.test(value)) return '720p';
  return value;
}
