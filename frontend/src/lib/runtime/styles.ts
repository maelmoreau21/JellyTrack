/** Percentage for a `style:` directive. A value that is not a finite number leaves the property unset. */
export function percent(value: number): string | undefined {
  return Number.isFinite(value) ? value + '%' : undefined;
}
