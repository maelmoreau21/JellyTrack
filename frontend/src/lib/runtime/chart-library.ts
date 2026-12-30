let library: Promise<unknown> | undefined;

/** Loads Chart.js once, as `window.Chart`. A failed download is tried again on the next call. */
export function loadChartLibrary(): Promise<unknown> {
  library ??= import('../pages/chart.min.js').catch(error => { library = undefined; throw error; });
  return library;
}
