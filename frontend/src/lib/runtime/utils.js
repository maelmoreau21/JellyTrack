// Formatting helpers shared by the pages.
export function createUtils({ State }) {
  const Utils = {
    escapeHtml(str) {
      if (str === undefined || str === null) return '';
      return String(str)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;')
        .replace(/'/g, '&#039;');
    },

    formatSeconds(seconds) {
      const s = Math.max(0, Math.round(seconds || 0));
      const h = Math.floor(s / 3600);
      const m = Math.floor((s % 3600) / 60);
      return [h > 0 && Utils.formatUnit(h, 'hour'), (m > 0 || !h) && Utils.formatUnit(m, 'minute')].filter(Boolean).join('\u00a0');
    },

    formatMs(ms) {
      return Utils.formatSeconds((ms || 0) / 1000);
    },

    /** Number with its unit as the language writes them. */
    formatUnit(value, unit, digits = 1) {
      const text = new Intl.NumberFormat(State.locale, { style: 'unit', unit, unitDisplay: 'short', maximumFractionDigits: digits }).format(value);
      // A visible space that keeps the unit with its number: some languages have a very thin one.
      const spaced = text.replace(/\s(?=\D+$)/, '\u00a0');
      // The English messages write "h" where the browser writes "hr".
      return State.locale === 'en' ? spaced.replace(/hr$/, 'h') : spaced;
    },

    /** Total time: « 132,4 h », or minutes below one hour. */
    formatHours(hours) {
      const value = Number(hours) || 0;
      const minutes = Math.round(Math.abs(value) * 60);
      if (value && minutes < 60) return Utils.formatUnit(Math.sign(value) * Math.max(1, minutes), 'minute');
      return Utils.formatUnit(value, 'hour');
    },

    /** File size: « 11,2 Go ». */
    formatSize(bytes) {
      const units = ['kilobyte', 'megabyte', 'gigabyte', 'terabyte'];
      let size = Math.max(0, Number(bytes) || 0) / 1024;
      if (!size) return Utils.formatUnit(0, 'megabyte');
      let unit = 0;
      while (size >= 1024 && unit < units.length - 1) {
        size /= 1024;
        unit++;
      }
      return Utils.formatUnit(size, units[unit]);
    },

    formatDate(dateStr) {
      if (!dateStr) return '-';
      try {
        const d = new Date(dateStr);
        if (isNaN(d.getTime())) return dateStr;
        return d.toLocaleDateString(State.locale, {
          year: 'numeric',
          month: 'short',
          day: 'numeric',
        });
      } catch (e) {
        return dateStr;
      }
    },

    formatDateTime(dateStr) {
      if (!dateStr) return '-';
      try {
        const d = new Date(dateStr);
        if (isNaN(d.getTime())) return dateStr;
        return d.toLocaleString(State.locale, {
          year: 'numeric',
          month: 'short',
          day: 'numeric',
          hour: '2-digit',
          minute: '2-digit',
        });
      } catch (e) {
        return dateStr;
      }
    },

    // Names in the interface language: Sunday first, January first.
    weekdays(width = 'short') {
      const format = new Intl.DateTimeFormat(State.locale, { weekday: width, timeZone: 'UTC' });
      return Array.from({ length: 7 }, (_, day) => format.format(Date.UTC(2023, 0, 1 + day)));
    },

    months() {
      const format = new Intl.DateTimeFormat(State.locale, { month: 'short', timeZone: 'UTC' });
      return Array.from({ length: 12 }, (_, month) => format.format(Date.UTC(2023, month, 1)));
    },

    formatNumber(num) {
      if (num === undefined || num === null) return '0';
      return new Intl.NumberFormat(State.locale).format(num);
    },

    /** « il y a 47 min », or an empty text without a valid date. */
    timeAgo(dateStr) {
      const time = dateStr ? new Date(dateStr).getTime() : NaN;
      if (Number.isNaN(time)) return '';
      const minutes = Math.max(0, Math.floor((Date.now() - time) / 60000));
      const format = new Intl.RelativeTimeFormat(State.locale, { numeric: 'auto', style: 'short' });
      if (minutes < 1) return format.format(0, 'second');
      if (minutes < 60) return format.format(-minutes, 'minute');
      if (minutes < 1440) return format.format(-Math.floor(minutes / 60), 'hour');
      return format.format(-Math.floor(minutes / 1440), 'day');
    },

  };
  return Utils;
}
