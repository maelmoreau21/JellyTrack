// Texts, formats, links and requests shared by the media pages.
import { onDestroy } from 'svelte';
import type { App } from '../../runtime/app';
import { messages } from './messages';
import type { MediaRef } from './types';

type Params = Record<string, unknown>;

const typeKeys: Record<string, string> = {
  Movie: 'common.movie',
  Series: 'common.seriesSingular',
  Season: 'common.season',
  Episode: 'common.episode',
  MusicAlbum: 'common.album',
  Audio: 'common.track',
  Track: 'common.track',
  Book: 'common.book',
  AudioBook: 'common.audiobook',
};

export function createMediaServices(app: App) {
  const { State, I18n, Utils } = app;

  // An unknown key shows the fallback, or else the key itself.
  const t = (key: string, params: Params = {}, fallback = ''): string => {
    const text = I18n.t(messages[key] || key, params as Record<string, string>, fallback);
    return String((typeof text === 'string' ? text : '') || fallback || key)
      .replace(/\{(\w+)\}/g, (_, name: string) => String(params[name] ?? `{${name}}`));
  };
  const ms = (value: unknown): string => Utils.formatMs(Number(value) || 0);
  /** Total of milliseconds, in hours. */
  const hours = (value: unknown) => Utils.formatHours(Number(value || 0) / 3600000);
  const count = (value: unknown) => Number(value || 0).toLocaleString(State.locale);
  const decimal = (value: unknown) => Number(value || 0).toLocaleString(State.locale, { maximumFractionDigits: 1 });
  const date = (value: string | null | undefined) => value && !Number.isNaN(Date.parse(value))
    ? new Date(value).toLocaleString(State.locale, { dateStyle: 'medium', timeStyle: 'short' })
    : t('unknown');
  const lower = (text: string) => text.toLocaleLowerCase(State.locale);

  const type = (kind: string) => t(typeKeys[kind] || 'mediaProfile.colType', {}, kind);
  const query = () => new URLSearchParams(window.location.search);

  // Links keep the chosen servers; `keepAll` keeps every parameter of the page.
  const link = (path: string, updates: Params = {}, keepAll = false) => {
    const params = keepAll ? query() : new URLSearchParams();
    if (!keepAll && query().has('servers')) params.set('servers', query().get('servers')!);
    for (const [key, value] of Object.entries(updates)) {
      if (value === '' || value == null) params.delete(key);
      else params.set(key, String(value));
    }
    return `${path}${params.size ? `?${params}` : ''}`;
  };
  const mediaLink = (media: MediaRef) => link(`/media/${encodeURIComponent(media.id)}`, { servers: media.serverId || query().get('servers') });
  const artistLink = (artist: string, serverId?: string | null) => link(`/media/artist/${encodeURIComponent(artist)}`, { servers: serverId });
  const profileLink = (user: { userId?: string | null }) => user.userId ? link(`/users/${encodeURIComponent(user.userId)}`) : link('/logs');
  const image = (media: Partial<MediaRef>, imageType = 'Primary', width = 360) => `/api/jellyfin/image?${new URLSearchParams({
    id: media.jellyfinMediaId || media.id || '',
    serverId: media.serverId || '',
    type: imageType,
    maxWidth: String(width),
    fallback: 'none',
  })}`;

  /** Reloads the current page with other parameters. */
  const update = (updates: Params) => app.Router.navigate(link(window.location.pathname, updates, true));

  return { app, t, tn: I18n.tn, ms, hours, count, decimal, date, lower, bytes: Utils.formatSize, type, query, link, mediaLink, artistLink, profileLink, image, update };
}

export type MediaServices = ReturnType<typeof createMediaServices>;

/** Call while a component initialises. The result turns false once an answer comes too late to be shown. */
export function whileShown(app: App): () => boolean {
  const { signal } = app.State.pageController;
  let mounted = true;
  onDestroy(() => { mounted = false; });
  return () => mounted && !signal.aborted;
}
