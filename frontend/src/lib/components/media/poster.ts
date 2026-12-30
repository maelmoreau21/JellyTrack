// Badges of a poster card.
import { playMethod } from '../playback/method';
import type { MediaServices } from './services';
import type { MediaItem } from './types';

const WEEK = 7 * 86400000;

export function isNew(media: MediaItem) {
  const age = Date.now() - Date.parse(media.dateAdded || media.createdAt || '');
  return age >= 0 && age < WEEK;
}

export function posterShape(media: MediaItem) {
  if (['MusicAlbum', 'Audio', 'Track'].includes(media.type)) return 'square';
  return media.type === 'Episode' ? 'wide' : 'portrait';
}

/** Bitrate of an album, resolution of a video, or share of a series played without conversion. */
export function qualityBadge(s: MediaServices, media: MediaItem): { label: string; level: string; hint?: string } | null {
  if (media.type === 'MusicAlbum') {
    return Number(media.bitrateKbps) > 0 ? { label: `${Math.round(Number(media.bitrateKbps))} KBPS`, level: 'music' } : null;
  }
  const resolution = media.displayResolution || media.resolution;
  if (resolution && resolution !== 'Unknown') {
    if (resolution === '4K') return { label: '4K UHD', level: 'uhd' };
    return { label: resolution, level: resolution === '1080p' ? 'hd' : 'other' };
  }
  if (media.type !== 'Series' || !(Number(media.plays) > 0)) return null;
  const direct = Number(media.directPlayPercent);
  const { label, hint } = playMethod(s.t, 'DirectPlay');
  return { label: `${label} ${Math.round(direct || 0)}%`, hint, level: direct >= 80 ? 'good' : direct >= 50 ? 'medium' : 'poor' };
}

export function shortDate(s: MediaServices, value: string | null | undefined) {
  if (!value || Number.isNaN(Date.parse(value))) return s.t('unknown');
  return new Date(value).toLocaleDateString(s.app.State.locale, { day: 'numeric', month: 'short' });
}
