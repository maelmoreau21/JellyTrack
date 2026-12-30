import { icon } from '../../runtime/app';

// Glyphs of the administration pages missing from, or different in, the navigation set.
const paths: Record<string, string> = {
  drive: '<path d="M22 12H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11Z"/><path d="M6 16h.01M10 16h.01"/>',
  radioTower: '<path d="m16 3 3 3a8 8 0 0 1 0 12l-3 3M8 3 5 6a8 8 0 0 0 0 12l3 3M12 12v10m-4 0 4-10 4 10"/><circle cx="12" cy="8" r="2"/>',
  shieldCheck: '<path d="M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.6 0C7.5 20.5 4 18 4 13V6c3 0 5.5-1.3 8-4 2.5 2.7 5 4 8 4z"/><path d="m9 12 2 2 4-4"/>',
  server: '<rect x="2" y="3" width="20" height="7" rx="2"/><rect x="2" y="14" width="20" height="7" rx="2"/><path d="M6 6h.01M6 17h.01"/>',
  arrowUpRight: '<path d="M7 17 17 7M7 7h10v10"/>',
  gauge: '<path d="m12 14 4-4M3.34 19a10 10 0 1 1 17.32 0Z"/>',
  download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3"/>',
  zap: '<path d="m13 2-10 12h8l-1 8 11-12h-8z"/>',
};

/** Constant SVG markup for `{@html}`. */
export function glyph(name: string): string {
  const path = paths[name];
  if (!path) return icon(name);
  return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${path}</svg>`;
}
