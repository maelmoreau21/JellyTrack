let library: Promise<unknown> | undefined;

/** Loads Chart.js once, as `window.Chart`. A failed download is tried again on the next call. */
export function loadChartLibrary(): Promise<unknown> {
  library ??= import('../pages/chart.min.js').then(() => {
    const { defaults } = (window as unknown as { Chart: { defaults: { font: { family: string } } } }).Chart;
    defaults.font.family = getComputedStyle(document.body).fontFamily;
  }).catch(error => { library = undefined; throw error; });
  return library;
}
