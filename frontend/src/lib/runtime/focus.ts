/**
 * Drops the focus held inside a block that is about to be rebuilt. Removing a focused element
 * makes the browser lay out the old and new content together, which moves the scroll position.
 */
export function releaseFocus(selector: string): void {
  const focused = document.activeElement;
  if (focused instanceof HTMLElement && focused.closest(selector)) focused.blur();
}
