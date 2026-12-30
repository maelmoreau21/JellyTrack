// Icon set of the media pages: constant SVG markup for `{@html}`.
const svg = (paths: string) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">${paths}</svg>`;

export const icons = {
  clock: svg('<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>'),
  eye: svg('<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>'),
  timer: svg('<circle cx="12" cy="14" r="8"/><path d="M9 2h6M12 6v8l3-3M19 5l2 2"/>'),
  award: svg('<circle cx="12" cy="8" r="6"/><path d="m8.2 13-1.2 9 5-3 5 3-1.2-9"/>'),
  Movie: svg('<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M7 3v18M17 3v18M3 8h4M17 8h4M3 16h4M17 16h4"/>'),
  Series: svg('<rect x="3" y="6" width="18" height="14" rx="2"/><path d="m8 2 4 4 4-4"/>'),
  MusicAlbum: svg('<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="2"/>'),
  music: svg('<path d="M9 18V5l12-2v13M9 8l12-2"/><ellipse cx="6" cy="18" rx="3" ry="3"/><ellipse cx="18" cy="16" rx="3" ry="3"/>'),
  person: svg('<circle cx="12" cy="8" r="4"/><path d="M4 21v-2a8 8 0 0 1 16 0v2"/>'),
  play: svg('<path d="m6 3 15 9-15 9V3Z"/>'),
  directors: svg('<path d="m4 5 16-3 1 5-18 3-1-5ZM5 10v10h16V7M7 4l4 4M14 3l4 4"/>'),
  actors: svg('<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75"/><circle cx="9" cy="7" r="4"/>'),
  server: svg('<rect x="2" y="2" width="20" height="8" rx="2"/><rect x="2" y="14" width="20" height="8" rx="2"/><path d="M6 6h.01M6 18h.01"/>'),
  studios: svg('<rect x="4" y="2" width="16" height="20" rx="2"/><path d="M9 22v-4h6v4M8 6h.01M16 6h.01M8 10h.01M16 10h.01M8 14h.01M16 14h.01"/>'),
  library: svg('<path d="M4 6v14M8 6v14M12 6v14m4-16 5 14"/>'),
  info: svg('<circle cx="12" cy="12" r="10"/><path d="M12 16v-4M12 8h.01"/>'),
  package: svg('<path d="m7 4 10 6M3 7l9 5 9-5M12 12v10"/><path d="m3 7 9-5 9 5v10l-9 5-9-5V7Z"/>'),
  calendar: svg('<rect x="3" y="4" width="18" height="18" rx="2"/><path d="M16 2v4M8 2v4M3 10h18"/>'),
  fileVideo: svg('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8l-6-6ZM14 2v6h6"/><path d="m10 12 5 3-5 3v-6Z"/>'),
  database: svg('<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 4 18 4 18 0V5M3 12c0 4 18 4 18 0"/>'),
  drive: svg('<path d="M5 4h14l3 11H2L5 4Z"/><rect x="2" y="15" width="20" height="6" rx="2"/><path d="M17 18h.01M13 18h.01"/>'),
  Book: svg('<path d="M4 3h13a2 2 0 0 1 2 2v16H6a2 2 0 0 1-2-2V3Zm0 14h15"/>'),
  all: svg('<path d="M4 3h16l-6 9v7l-4 2v-9L4 3Z"/>'),
  search: svg('<circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/>'),
  recent: svg('<path d="m12 2 2.5 7.5L22 12l-7.5 2.5L12 22l-2.5-7.5L2 12l7.5-2.5L12 2Z"/>'),
  video: svg('<path d="m16 8 6-4v16l-6-4"/><rect x="2" y="6" width="14" height="12" rx="2"/>'),
  trendingUp: svg('<path d="m22 7-8.5 8.5-5-5L2 17M16 7h6v6"/>'),
  chevron: svg('<path d="m9 18 6-6-6-6"/>'),
  arrowLeft: svg('<path d="m12 19-7-7 7-7M5 12h14"/>'),
  activity: svg('<path d="M22 12h-4l-3 9L9 3l-3 9H2"/>'),
  headphones: svg('<path d="M3 14v-3a9 9 0 0 1 18 0v3"/><rect x="3" y="13" width="4" height="8" rx="2"/><rect x="17" y="13" width="4" height="8" rx="2"/>'),
  languages: svg('<path d="m5 8 6 6m-7 0 6-6 2-5M2 5h12M7 2h1m6 20 4-10 4 10m-6-4h4"/>'),
  fastForward: svg('<path d="m13 19 9-7-9-7v14ZM2 19l9-7-9-7v14Z"/>'),
  gauge: svg('<path d="M12 14l4-4M20.3 18a9 9 0 1 0-16.6 0Z"/>'),
  rotateCcw: svg('<path d="M3 11a9 9 0 1 1 2.7 6.7M3 3v8h8"/>'),
  pause: svg('<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>'),
  flame: svg('<path d="M8.5 14.5A6 6 0 0 1 12 3c0 5 6 5 6 11a6 6 0 0 1-12 0c0-2 1-3 2-4 0 2 .5 3 2.5 4.5Z"/>'),
  lightbulb: svg('<path d="M9 18h6M9 22h6M9 14a6 6 0 1 1 6 0v4H9v-4Z"/>'),
  layers: svg('<path d="m12 3 10 6-10 6L2 9l10-6Zm-10 12 10 6 10-6M2 12l10 6 10-6"/>'),
  listMusic: svg('<path d="M4 6h12M4 11h12M4 16h5M19 10v10M19 10l3-1"/><circle cx="16" cy="20" r="3"/>'),
  rotatePoster: svg('<path d="M20 7v5h-5M4 17v-5h5M6 6a8 8 0 0 1 13 3M18 18a8 8 0 0 1-13-3"/>'),
};

export type IconName = keyof typeof icons;

/** Icon for a name that comes from data, such as a media type. */
export function iconFor(name: string | null | undefined, fallback: IconName = 'Movie'): IconName {
  return name && Object.hasOwn(icons, name) ? name as IconName : fallback;
}

/** Icons shown before some section headings, by title key. */
export const sectionIcons: Record<string, IconName> = {
  'mediaProfile.telemetrySummary': 'activity',
  'mediaProfile.behaviorTitle': 'activity',
  'mediaProfile.audioLanguages': 'headphones',
  'mediaProfile.subtitlesTitle': 'languages',
  'mediaProfile.timelineTitle': 'activity',
  'mediaProfile.seasons': 'Movie',
  'mediaProfile.episodes': 'play',
  'mediaProfile.tracks': 'listMusic',
  'mediaProfile.multiVersionsTitle': 'layers',
  'mediaProfile.cast': 'person',
};
