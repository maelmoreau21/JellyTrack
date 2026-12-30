// Yearly activity calendar: weeks in columns, Monday to Sunday in rows.
import type { HeatmapDay } from './types';

const DAY_MS = 86400000;

export interface CalendarCell {
  date: string;
  count: number;
  level: number;
  inYear: boolean;
}

export interface YearCalendar {
  total: number;
  /** Header cells: a month over its weeks, or an empty cell. */
  months: { month: number | null; span: number }[];
  rows: CalendarCell[][];
}

/** Colour level (0 to 4) of a day, compared with the average day and the busiest one. */
function levelScale(counts: number[]): (count: number) => number {
  const active = counts.filter(count => count > 0);
  const mean = active.length ? active.reduce((sum, count) => sum + count, 0) / active.length : 0;
  const highest = active.length ? Math.max(...active) : 0;
  return count => {
    if (!count || count <= 0) return 0;
    if (mean <= 0) return 1;
    if (count <= mean) return count / mean < 0.5 ? 1 : 2;
    if (highest <= mean) return 3;
    return (count - mean) / (highest - mean) < 0.45 ? 3 : 4;
  };
}

function monthHeaders(firstMonday: number, weeks: number, year: number): YearCalendar['months'] {
  const headers: YearCalendar['months'] = [];
  let lastMonth = -1;
  for (let week = 0; week < weeks; week++) {
    const monday = new Date(firstMonday + week * 7 * DAY_MS);
    const month = monday.getUTCMonth();
    const current = headers.at(-1);
    if (monday.getUTCFullYear() === year && month !== lastMonth) {
      headers.push({ month, span: 1 });
      lastMonth = month;
    } else if (current && current.month !== null) current.span++;
    else headers.push({ month: null, span: 1 });
  }
  return headers;
}

export function yearCalendar(days: HeatmapDay[], year: number): YearCalendar {
  const counts = new Map(days.map(day => [day.date, day.count]));
  const level = levelScale([...counts.values()]);
  const firstDay = Date.UTC(year, 0, 1);
  const offset = (new Date(firstDay).getUTCDay() + 6) % 7;
  const firstMonday = firstDay - offset * DAY_MS;
  const weeks = Math.ceil(((Date.UTC(year + 1, 0, 1) - firstDay) / DAY_MS + offset) / 7);

  return {
    total: days.filter(day => day.date.startsWith(String(year))).reduce((sum, day) => sum + day.count, 0),
    months: monthHeaders(firstMonday, weeks, year),
    rows: Array.from({ length: 7 }, (_, weekday) => Array.from({ length: weeks }, (_, week) => {
      const day = new Date(firstMonday + (week * 7 + weekday) * DAY_MS);
      const date = day.toISOString().slice(0, 10);
      const inYear = day.getUTCFullYear() === year;
      const count = inYear ? counts.get(date) || 0 : 0;
      return { date, count, level: level(count), inYear };
    })),
  };
}
