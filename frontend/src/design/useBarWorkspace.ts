import { useState } from "react";
import { cloneRows, type TimelineRow } from "../state/fixtures";
import type { RowSize } from "./RowSizeSwitch";
import type { TimelineLength } from "./timeline";

type PatternKind = "beat" | "pad";

const ROW_SIZES: RowSize[] = ["thin", "normal", "thick"];

export function useBarWorkspace() {
  const [timelineLength, setTimelineLength] = useState<TimelineLength>(16);
  const [rowSizes, setRowSizes] = useState<Record<PatternKind, RowSize>>({
    beat: "normal",
    pad: "normal",
  });
  const [drafts, setDrafts] = useState<Record<string, TimelineRow[]>>({});

  const getDraft = (kind: PatternKind, id: string) => drafts[`${kind}:${id}`];

  const setDraft = (kind: PatternKind, id: string, rows: TimelineRow[]) => {
    const key = `${kind}:${id}`;
    setDrafts((current) => ({ ...current, [key]: cloneRows(rows) }));
  };

  const clearDraft = (kind: PatternKind, id: string) => {
    const key = `${kind}:${id}`;
    setDrafts((current) => {
      if (!(key in current)) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
  };

  const setRowSize = (kind: PatternKind, size: RowSize) => {
    setRowSizes((current) => ({ ...current, [kind]: size }));
  };

  const cycleRowSize = (kind: PatternKind) => {
    setRowSizes((current) => {
      const index = ROW_SIZES.indexOf(current[kind]);
      return { ...current, [kind]: ROW_SIZES[(index + 1) % ROW_SIZES.length] };
    });
  };

  return {
    timelineLength,
    setTimelineLength,
    rowSizes,
    setRowSize,
    cycleRowSize,
    getDraft,
    setDraft,
    clearDraft,
  };
}
