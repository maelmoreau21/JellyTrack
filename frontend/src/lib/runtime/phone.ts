// What the pages do differently on a phone, where a panel hides the list it filters.
export const isPhone = () => matchMedia('(max-width: 767px)').matches;

/** Brings the results of a filter into view on a phone, where they start below the screen. */
export function showOnPhone(selector: string): void {
  if (!isPhone()) return;
  const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
  document.querySelector(selector)?.scrollIntoView({ behavior: calm ? 'auto' : 'smooth', block: 'start' });
}
