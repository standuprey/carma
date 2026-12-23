import { useState } from "react";
import { cloneRows, type TimelineRow } from "../state/fixtures";
import type { TimelineLength } from "./timeline";

type PatternKind = "beat" | "pad";

export function useBarWorkspace() {
  const [timelineLength, setTimelineLength] = useState<TimelineLength>(16);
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

  return { timelineLength, setTimelineLength, getDraft, setDraft, clearDraft };
}
