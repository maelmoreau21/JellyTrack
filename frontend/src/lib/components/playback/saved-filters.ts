// Named filters kept in the browser, shared by the history and profile pages.
const STORAGE_KEY = 'jellytrack-saved-filters';
export const MAXIMUM_SAVED = 10;

export interface SavedFilter { name: string; url?: string; query?: string; createdAt?: string }

export function readSavedFilters(): SavedFilter[] {
  try {
    const saved = JSON.parse(localStorage.getItem(STORAGE_KEY) || '[]');
    return Array.isArray(saved) ? saved.filter(entry => entry && typeof entry === 'object') : [];
  } catch {
    return [];
  }
}

export function storeSavedFilters(saved: SavedFilter[]) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(saved));
}

export function addSavedFilter(saved: SavedFilter[], name: string, url: string): SavedFilter[] {
  return [{ name, url, createdAt: new Date().toISOString() }, ...saved].slice(0, MAXIMUM_SAVED);
}
