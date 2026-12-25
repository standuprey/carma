import { useState } from "react";
import type { TimelineRow } from "../state/fixtures";

interface PatternGridProps {
  variant: "beat" | "pad";
  rows: TimelineRow[];
  timelineLength: number;
  onToggle: (rowIndex: number, step: number) => void;
}

function cellKey(row: number, step: number): string {
  return `${row}:${step}`;
}

export default function PatternGrid({ variant, rows, timelineLength, onToggle }: PatternGridProps) {
  const steps = Array.from({ length: timelineLength }, (_, index) => index);
  const [active, setActive] = useState({ row: 0, step: 0 });
  const [cells] = useState(() => new Map<string, HTMLInputElement>());
  const activeRow = Math.min(active.row, Math.max(rows.length - 1, 0));
  const activeStep = Math.min(active.step, Math.max(timelineLength - 1, 0));
  const at = { row: activeRow, step: activeStep };

  const focusCell = (row: number, step: number) => {
    const next = {
      row: Math.max(0, Math.min(row, rows.length - 1)),
      step: Math.max(0, Math.min(step, timelineLength - 1)),
    };
    setActive(next);
    cells.get(cellKey(next.row, next.step))?.focus();
  };

  const move = (key: string) => {
    if (key === "ArrowLeft") focusCell(at.row, at.step - 1);
    else if (key === "ArrowRight") focusCell(at.row, at.step + 1);
    else if (key === "ArrowUp") focusCell(at.row - 1, at.step);
    else if (key === "ArrowDown") focusCell(at.row + 1, at.step);
    else if (key === "Home") focusCell(at.row, 0);
    else if (key === "End") focusCell(at.row, timelineLength - 1);
    else return false;
    return true;
  };

  return (
    <div className="rows-wrap" role="grid" aria-label={`${variant} pattern grid`}>
      {rows.map((row, rowIndex) => (
        <div className={`grid-row ${variant}-row`} role="row" key={row.label}>
          <span className="row-label" role="rowheader">{row.label}</span>
          <div className={`steps ${variant}-steps`}>
            {steps.map((step) => {
              const focused = rowIndex === at.row && step === at.step;
              return (
                <input
                  key={step}
                  type="checkbox"
                  className="step"
                  aria-label={`${row.label} step ${step + 1}`}
                  checked={row.steps.includes(step)}
                  tabIndex={focused ? 0 : -1}
                  ref={(element) => {
                    if (element) cells.set(cellKey(rowIndex, step), element);
                    else cells.delete(cellKey(rowIndex, step));
                  }}
                  onFocus={() => setActive({ row: rowIndex, step })}
                  onKeyDown={(event) => {
                    if (move(event.key)) event.preventDefault();
                  }}
                  onChange={() => onToggle(rowIndex, step)}
                />
              );
            })}
          </div>
        </div>
      ))}
    </div>
  );
}
