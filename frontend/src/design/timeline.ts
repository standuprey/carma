import type { TimelineRow } from "../state/fixtures";

export const TIMELINE_LENGTHS = [1, 4, 8, 16, 32, 64] as const;
export type TimelineLength = (typeof TIMELINE_LENGTHS)[number];

export function cloneRows(rows: TimelineRow[]): TimelineRow[] {
  return rows.map((row) => ({ label: row.label, steps: [...row.steps] }));
}

export function rowsEqual(a: TimelineRow[], b: TimelineRow[]): boolean {
  if (a.length !== b.length) return false;
  return a.every((row, index) => {
    const other = b[index];
    return (
      row.label === other.label &&
      row.steps.length === other.steps.length &&
      row.steps.every((step, stepIndex) => step === other.steps[stepIndex])
    );
  });
}

export function toggleStep(rows: TimelineRow[], rowIndex: number, step: number): TimelineRow[] {
  return rows.map((row, index) => {
    if (index !== rowIndex) return row;
    const active = row.steps.includes(step);
    const steps = active
      ? row.steps.filter((value) => value !== step)
      : [...row.steps, step].sort((left, right) => left - right);
    return { ...row, steps };
  });
}
