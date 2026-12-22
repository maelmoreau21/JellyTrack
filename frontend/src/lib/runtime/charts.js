// Chart.js instances and their shared styling.
export function createChartHelper(I18n) {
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
      const isDark = document.documentElement.classList.contains('dark');
      return {
        text: isDark ? '#94A3B8' : '#64748B',
        grid: isDark ? 'rgba(148, 163, 184, 0.12)' : 'rgba(15, 23, 42, 0.08)',
        tooltipBg: isDark ? '#0F172A' : '#FFFFFF',
        tooltipTitle: isDark ? '#F1F5F9' : '#0F172A',
        tooltipText: isDark ? '#94A3B8' : '#64748B',
        tooltipBorder: isDark ? 'rgba(34, 211, 238, 0.3)' : 'rgba(79, 70, 229, 0.25)',
        primary: isDark ? '#22D3EE' : '#4F46E5',
        primaryGlow: isDark ? 'rgba(34, 211, 238, 0.2)' : 'rgba(79, 70, 229, 0.15)',
        secondary: isDark ? '#A855F7' : '#7C3AED',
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
        cornerRadius: 8,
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

    formatCompactHours(val) {
      const v = Number(val);
      if (!Number.isFinite(v) || v === 0) return '0h';
      const abs = Math.abs(v);
      const sign = v < 0 ? '-' : '';
      if (abs < 1 / 60) return `${sign}${Math.max(1, Math.round(abs * 3600))}s`;
      if (abs < 1) return `${sign}${Math.round(abs * 60)}m`;
      if (abs < 10) return `${sign}${abs.toFixed(1).replace(/\.0$/, '')}h`;
      return `${sign}${Math.round(abs)}h`;
    },

    renderLine(canvasId, labels, data, label = 'Lectures', color = null) {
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
            backgroundColor: col + '22',
            fill: true,
            tension: 0.35,
            borderWidth: 2.5,
            pointRadius: 3,
            pointHoverRadius: 6,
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
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 11 } },
            },
            y: {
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
        backgroundColor: d.fill ? (d.color + '22') : 'transparent',
        fill: !!d.fill,
        tension: 0.35,
        borderWidth: 2.2,
        pointRadius: 2,
        pointHoverRadius: 5,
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
                font: { size: 11, weight: '500' },
                boxWidth: 12,
                boxHeight: 12,
                usePointStyle: true,
              },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => `${ctx.dataset.label}: ${ChartHelper.formatCompactHours(ctx.parsed.y)}`
            } : {})),
          },
          scales: {
            x: {
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 10 }, maxRotation: 0, autoSkip: true },
            },
            y: {
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 10 },
                callback: options.isHours ? (v) => ChartHelper.formatCompactHours(v) : (v) => v,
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
            label: options.label || 'Sessions',
            data,
            backgroundColor: bgColors,
            borderRadius: 4,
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
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || {}, { padding: 8 }),
          },
          scales: {
            x: {
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 10 } },
            },
            y: {
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 10 },
                precision: 0,
                callback: options.isHours ? (v) => `${v}h` : (v) => v,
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
            label: options.label || 'Valeur',
            data,
            backgroundColor: options.backgroundColors || tc.primary,
            borderRadius: 4,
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
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 10 }, precision: 0 },
              beginAtZero: true,
            },
            y: {
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 11, weight: '600' } },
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

      const defaultColors = ['#38BDF8', '#22C55E', '#F59E0B', '#A855F7', '#EC4899', '#6366F1'];

      this.instances[canvasId] = new Chart(ctx, {
        type: 'doughnut',
        data: {
          labels,
          datasets: [{
            data,
            backgroundColor: options.colors || defaultColors,
            borderWidth: 0,
          }],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          cutout: options.cutout || '68%',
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
                font: { size: 11, weight: '500' },
                boxWidth: 10,
                boxHeight: 10,
                usePointStyle: true,
              },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || {
              label: (ctx) => {
                const val = ctx.parsed;
                const total = ctx.dataset.data.reduce((a, b) => a + Number(b || 0), 0);
                const pct = total > 0 ? Math.round((val / total) * 100) : 0;
                return `${ctx.label}: ${options.isHours ? ChartHelper.formatCompactHours(val) : val} (${pct}%)`;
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
            backgroundColor: d.color + '44',
            fill: true,
            tension: 0.3,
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
              labels: { color: tc.text, font: { size: 11 }, boxWidth: 10, usePointStyle: true },
            },
            tooltip: this.buildTooltipOptions(tc, {}, { padding: 8 }),
          },
          scales: {
            x: {
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 10 } },
            },
            y: {
              stacked: true,
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 10 }, precision: 0 },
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
            label: options.label || 'Valeur',
            data,
            borderColor: col,
            backgroundColor: col + '33',
            fill: true,
            tension: 0.35,
            borderWidth: 2,
            pointRadius: 2,
            pointHoverRadius: 5,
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
              label: (ctx) => `${ctx.dataset.label}: ${ChartHelper.formatCompactHours(ctx.parsed.y)}`
            } : {}), { padding: 8 }),
          },
          scales: {
            x: {
              grid: { color: tc.grid },
              ticks: { color: tc.text, font: { size: 10 } },
            },
            y: {
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 10 },
                precision: 0,
                callback: options.isHours ? (v) => `${v}h` : (v) => v,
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
              labels: { color: tc.text, font: { size: 11 }, boxWidth: 10, usePointStyle: true },
            },
            tooltip: this.buildTooltipOptions(tc, options.tooltipCallbacks || (options.isHours ? {
              label: (ctx) => `${ctx.dataset.label}: ${ChartHelper.formatCompactHours(ctx.parsed.y)}`
            } : {}), { padding: 8 }),
          },
          scales: {
            x: {
              stacked: true,
              grid: { display: false },
              ticks: { color: tc.text, font: { size: 10 } },
            },
            y: {
              stacked: true,
              grid: { color: tc.grid },
              ticks: {
                color: tc.text,
                font: { size: 10 },
                precision: 0,
                callback: options.isHours ? (v) => `${v}h` : (v) => v,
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
