import type { TimelineRow } from "../state/fixtures";

interface PatternGridProps {
  variant: "beat" | "pad";
  rows: TimelineRow[];
  timelineLength: number;
  onToggle: (rowIndex: number, step: number) => void;
}

export default function PatternGrid({ variant, rows, timelineLength, onToggle }: PatternGridProps) {
  const steps = Array.from({ length: timelineLength }, (_, index) => index);
  return (
    <div className="rows-wrap">
      {rows.map((row, rowIndex) => (
        <div className={`grid-row ${variant}-row`} key={row.label}>
          <span className="row-label">{row.label}</span>
          <div className={`steps ${variant}-steps`}>
            {steps.map((step) => (
              <input
                key={step}
                type="checkbox"
                className="step"
                aria-label={`${row.label} step ${step + 1}`}
                checked={row.steps.includes(step)}
                onChange={() => onToggle(rowIndex, step)}
              />
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}
