import { series, seriesColors, token } from './palette';

// Chart.js instances and their shared styling.
export function createChartHelper(I18n, Utils) {
  const ChartHelper = {
    instances: {},

    destroy(id) {
      if (this.instances[id]) {
        try { this.instances[id].destroy(); } catch (e) {}
        delete this.instances[id];
      }
      const canvas = document.getElementById(id);
      if (canvas) {
        canvas.style.display = '';
        const parent = canvas.parentElement;
        if (parent) {
          const emptyEl = parent.querySelector('.chart-empty-state');
          if (emptyEl) emptyEl.style.display = 'none';
        }
      }
    },

    showEmpty(id, message = I18n.t('ui.noDataAvailable')) {
      this.destroy(id);
      const canvas = document.getElementById(id);
      if (!canvas) return;
      const parent = canvas.parentElement;
      if (!parent) return;
      let emptyEl = parent.querySelector('.chart-empty-state');
      if (!emptyEl) {
        emptyEl = document.createElement('div');
        emptyEl.className = 'chart-empty-state';
        parent.appendChild(emptyEl);
      }
      emptyEl.innerHTML = `
        <svg class="chart-empty-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75">
          <path d="M3 3v18h18" /><path d="M18 17V9" /><path d="M13 17V5" /><path d="M8 17v-3" />
        </svg>
        <span>${message}</span>
      `;
      canvas.style.display = 'none';
      emptyEl.style.display = 'flex';
    },

    getThemeColors() {
      return {
        text: token('muted-foreground'),
        grid: token('border-subtle'),
        surface: token('surface-card'),
        tooltipBg: token('surface-raised'),
        tooltipTitle: token('foreground'),
        tooltipText: token('muted-foreground'),
        tooltipBorder: token('border-strong'),
        primary: series(0),
      };
    },

    buildTooltipOptions(tc, callbacks = {}, extra = {}) {
      const mergedCallbacks = {
        labelColor(ctx) {
          const ds = ctx.dataset || {};
          const rawBg = Array.isArray(ds.backgroundColor) ? ds.backgroundColor[ctx.dataIndex] : ds.backgroundColor;
          const rawBorder = Array.isArray(ds.borderColor) ? ds.borderColor[ctx.dataIndex] : ds.borderColor;
          const color = (rawBorder && rawBorder !== 'transparent')
            ? rawBorder
            : (rawBg && rawBg !== 'transparent' ? rawBg : tc.primary);
          return {
            borderColor: color,
            backgroundColor: color,
            borderWidth: 0,
            borderRadius: 4,
          };
        },
        ...callbacks,
      };
      return {
        backgroundColor: tc.tooltipBg,
        titleColor: tc.tooltipTitle,
        bodyColor: tc.tooltipText,
        borderColor: tc.tooltipBorder,
        borderWidth: 1,
        cornerRadius: 6,
        padding: 10,
        titleMarginBottom: 6,
        bodySpacing: 5,
        boxWidth: 8,
        boxHeight: 8,
        boxPadding: 6,
        usePointStyle: true,
        callbacks: mergedCallbacks,
        ...extra,
      };
    },

    renderLine(canvasId, labels, data, label = '', color = null) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();
      const col = color || tc.primary;

      this.instances[canvasId] = new Chart(ctx, {
        type: 'line',
        data: {
          labels,
          datasets: [{
            label,
            data,
            borderColor: col,
            backgroundColor: col + '1f',
            fill: true,
            cubicInterpolationMode: 'monotone',
            borderWidth: 2,
            pointRadius: 0,
            pointHoverRadius: 4,
          }],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          plugins: {
            legend: { display: false },
            tooltip: this.buildTooltipOptions(tc, {}, { displayColors: false }),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
              border: { display: false },
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 11 }, precision: 0 },
              beginAtZero: true,
            },
          },
        },
      });
    },

    renderMultiLine(canvasId, labels, datasets, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      const formattedDatasets = datasets.map(d => ({
        label: d.label,
        data: d.data,
        borderColor: d.color,
        pointBackgroundColor: d.color,
        backgroundColor: d.fill ? (d.color + '1f') : 'transparent',
        fill: !!d.fill,
        cubicInterpolationMode: 'monotone',
        borderWidth: 2,
        pointRadius: 0,
        pointHoverRadius: 4,
        yAxisID: d.yAxisID || 'y',
      }));

      this.instances[canvasId] = new Chart(ctx, {
        type: 'line',
        data: { labels, datasets: formattedDatasets },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          interaction: { mode: 'index', intersect: false },
          plugins: {
            legend: {
              display: options.showLegend !== false,
              position: 'top',
              align: 'end',
              labels: {
                color: tc.text,
                font: { size: 12 },
                boxWidth: 8,
                boxHeight: 8,
                usePointStyle: true,
              },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => `${ctx.dataset.label}: ${Utils.formatHours(ctx.parsed.y)}`
            } : {})),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 }, maxRotation: 0, autoSkip: true },
            },
            y: {
              border: { display: false },
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 11 },
                callback: options.isHours ? (v) => Utils.formatHours(v) : (v) => v,
              },
              beginAtZero: true,
            },
          },
        },
      });
    },

    renderBar(canvasId, labels, data, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      const bgColors = options.backgroundColors || tc.primary;

      this.instances[canvasId] = new Chart(ctx, {
        type: 'bar',
        data: {
          labels,
          datasets: [{
            label: options.label || '',
            data,
            backgroundColor: bgColors,
            borderRadius: 3,
            maxBarThickness: 32,
          }],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          onClick: options.onClick ? (evt, elements) => {
            if (elements && elements.length > 0) {
              const idx = elements[0].index;
              options.onClick(idx, labels[idx], data[idx]);
            }
          } : undefined,
          plugins: {
            legend: { display: false },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => Utils.formatHours(ctx.parsed.y)
            } : {}), { padding: 8 }),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
              border: { display: false },
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 11 },
                precision: 0,
                callback: options.isHours ? (v) => Utils.formatHours(v) : (v) => v,
              },
              beginAtZero: true,
            },
          },
        },
      });
    },

    renderHorizontalBar(canvasId, labels, data, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      this.instances[canvasId] = new Chart(ctx, {
        type: 'bar',
        data: {
          labels,
          datasets: [{
            label: options.label || '',
            data,
            backgroundColor: options.backgroundColors || tc.primary,
            borderRadius: 3,
            maxBarThickness: 32,
          }],
        },
        options: {
          indexAxis: 'y',
          responsive: true,
          maintainAspectRatio: false,
          onClick: options.onClick ? (event, elements) => {
            if (!elements?.length) return;
            const hit = elements[0]; options.onClick(hit.index, labels[hit.index], hit.datasetIndex);
          } : undefined,
          plugins: {
            legend: { display: false },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || {}, { padding: 8 }),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 }, precision: 0 },
              beginAtZero: true,
            },
            y: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 12 } },
            },
          },
        },
      });
    },

    renderDoughnut(canvasId, labels, data, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      this.instances[canvasId] = new Chart(ctx, {
        type: 'doughnut',
        data: {
          labels,
          datasets: [{
            data,
            backgroundColor: options.colors || seriesColors(),
            borderColor: tc.surface,
            borderWidth: 2,
          }],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          cutout: options.cutout || '72%',
          onClick: options.onClick ? (evt, elements) => {
            if (elements && elements.length > 0) {
              const idx = elements[0].index;
              options.onClick(idx, labels[idx], data[idx]);
            }
          } : undefined,
          plugins: {
            legend: {
              display: options.showLegend !== false,
              position: options.legendPosition || 'bottom',
              labels: {
                color: tc.text,
                font: { size: 12 },
                boxWidth: 8,
                boxHeight: 8,
                usePointStyle: true,
              },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || {
              label: (ctx) => {
                const val = ctx.parsed;
                const total = ctx.dataset.data.reduce((a, b) => a + Number(b || 0), 0);
                const pct = total > 0 ? Math.round((val / total) * 100) : 0;
                return `${ctx.label}: ${options.isHours ? Utils.formatHours(val) : val} (${pct}%)`;
              },
            }),
          },
        },
      });
    },

    renderStackedArea(canvasId, labels, datasets, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      this.instances[canvasId] = new Chart(ctx, {
        type: 'line',
        data: {
          labels,
          datasets: datasets.map(d => ({
            label: d.label,
            data: d.data,
            borderColor: d.color,
            backgroundColor: d.color + '2e',
            fill: true,
            cubicInterpolationMode: 'monotone',
            borderWidth: 2,
            pointRadius: 0,
            pointHoverRadius: 4,
          })),
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          interaction: { mode: 'index', intersect: false },
          plugins: {
            legend: {
              position: 'top',
              align: 'end',
              labels: { color: tc.text, font: { size: 12 }, boxWidth: 8, boxHeight: 8, usePointStyle: true },
            },
            tooltip: this.buildTooltipOptions(tc, {}, { padding: 8 }),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
              stacked: true,
              border: { display: false },
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 11 }, precision: 0 },
              beginAtZero: true,
            },
          },
        },
      });
    },

    renderArea(canvasId, labels, data, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();
      const col = options.color || tc.primary;

      this.instances[canvasId] = new Chart(ctx, {
        type: 'line',
        data: {
          labels,
          datasets: [{
            label: options.label || '',
            data,
            borderColor: col,
            backgroundColor: col + '1f',
            fill: true,
            cubicInterpolationMode: 'monotone',
            borderWidth: 2,
            pointRadius: 0,
            pointHoverRadius: 4,
          }],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          onClick: options.onClick ? (event, elements) => {
            if (!elements?.length) return;
            const hit = elements[0]; options.onClick(hit.index, labels[hit.index], hit.datasetIndex);
          } : undefined,
          plugins: {
            legend: { display: false },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => `${ctx.dataset.label}: ${Utils.formatHours(ctx.parsed.y)}`
            } : {}), { padding: 8 }),
          },
          scales: {
            x: {
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
              border: { display: false },
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 11 },
                precision: 0,
                callback: options.isHours ? (v) => Utils.formatHours(v) : (v) => v,
              },
              beginAtZero: true,
            },
          },
        },
      });
    },

    renderStackedBar(canvasId, labels, datasets, options = {}) {
      this.destroy(canvasId);
      const ctx = document.getElementById(canvasId);
      if (!ctx || !window.Chart) return;
      const tc = this.getThemeColors();

      this.instances[canvasId] = new Chart(ctx, {
        type: 'bar',
        data: {
          labels,
          datasets: datasets.map(d => ({
            label: d.label,
            data: d.data,
            backgroundColor: d.color,
            borderRadius: options.borderRadius || 2,
            stack: 'stack0',
          })),
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          onClick: options.onClick ? (event, elements) => {
            if (!elements?.length) return;
            const hit = elements[0]; options.onClick(hit.index, labels[hit.index], hit.datasetIndex);
          } : undefined,
          interaction: { mode: 'index', intersect: false },
          plugins: {
            legend: {
              display: options.showLegend !== false,
              position: 'top',
              align: 'end',
              labels: { color: tc.text, font: { size: 12 }, boxWidth: 8, boxHeight: 8, usePointStyle: true },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => `${ctx.dataset.label}: ${Utils.formatHours(ctx.parsed.y)}`
            } : {}), { padding: 8 }),
          },
          scales: {
            x: {
              stacked: true,
              border: { display: false },
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
              stacked: true,
              border: { display: false },
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 11 },
                precision: 0,
                callback: options.isHours ? (v) => Utils.formatHours(v) : (v) => v,
              },
              beginAtZero: true,
            },
          },
        },
      });
    },
  };
  return ChartHelper;
}
