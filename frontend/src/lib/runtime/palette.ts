// Colours of the design tokens, for what draws on a canvas. Read when drawing: they follow the theme.
export const token = (name: string) => getComputedStyle(document.documentElement).getPropertyValue('--' + name).trim();

/** Series colour, in the fixed order of the tokens: a series keeps its colour whatever is filtered. */
export const series = (index: number) => token('series-' + (index % 8 + 1));
export const seriesColors = (count = 8) => Array.from({ length: count }, (_, index) => series(index));

/** One colour for every bar, full strength for the highest only. */
export function highlightPeak(values: number[]): string[] {
  const highest = Math.max(...values, 0);
  return values.map(value => value === highest && highest > 0 ? series(0) : series(0) + '73');
}
