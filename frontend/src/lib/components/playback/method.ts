// How a media is sent to the player: the same name, explanation and colour on every page.
type Translate = (key: string) => unknown;
type Tone = 'success' | 'info' | 'warning' | '';

export interface PlayMethod { label: string; hint: string; tone: Tone;
  /** Design token, to be read when drawing. */
  color: string }

/** What tells a sound from a picture when the server converts a playback. */
export interface ConvertedMedia { type?: string | null; videoCodec?: string | null }

const DIRECT = { key: 'directPlay', tone: 'success', series: 'series-1' } as const;
const STREAM = { key: 'directStream', tone: 'info', series: 'series-3' } as const;
const CONVERSION = { key: 'transcode', tone: 'warning', series: 'series-2' } as const;

/** The part converted, when the codecs say it. A finished playback often keeps no video codec. */
function convertedPart(media: ConvertedMedia): 'audioConversion' | 'videoConversion' | undefined {
  if (/audio|track/i.test(media.type || '') || /^(copy|direct)$/i.test(media.videoCodec || '')) return 'audioConversion';
  return media.videoCodec ? 'videoConversion' : undefined;
}

export function playMethod(t: Translate, value: string | null | undefined, media: ConvertedMedia = {}): PlayMethod {
  const name = value || '';
  const known = /transcod/i.test(name) ? CONVERSION : /stream|remux/i.test(name) ? STREAM : /direct ?play/i.test(name) ? DIRECT : undefined;
  if (!known) {
    const label = /^download$/i.test(name) ? t('logs.timeline.label.download') : name;
    return { label: String(label || t('common.unknown')), hint: '', tone: '', color: 'muted-foreground' };
  }
  const part = known === CONVERSION ? convertedPart(media) : undefined;
  return {
    label: String(t(`playback.${part || known.key}`) || name),
    hint: String(t(`playback.${part || known.key}Hint`)),
    tone: known.tone,
    color: known.series,
  };
}
