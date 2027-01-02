import { useState, type Dispatch, type SetStateAction } from "react";
import { cloneRows, type Section, type TimelineRow } from "../state/fixtures";
import type { RowSize } from "./RowSizeSwitch";
import type { TimelineLength } from "./timeline";

type PatternKind = "beat" | "pad";

export interface SectionMeta {
  mute: boolean;
  solo: boolean;
  gain: number;
  pan: number;
}

const ROW_SIZES: RowSize[] = ["thin", "normal", "thick"];

function initialMeta(): Record<Section, SectionMeta> {
  return {
    beat: { mute: false, solo: false, gain: 9, pan: 0 },
    pad: { mute: false, solo: false, gain: 7, pan: 0 },
    bass: { mute: false, solo: false, gain: 10, pan: 0 },
  };
}

export interface BarWorkspaceState {
  timelineLength: TimelineLength;
  setTimelineLength: Dispatch<SetStateAction<TimelineLength>>;
  rowSizes: Record<PatternKind, RowSize>;
  setRowSize: (kind: PatternKind, size: RowSize) => void;
  cycleRowSize: (kind: PatternKind) => void;
  getDraft: (kind: PatternKind, id: string) => TimelineRow[] | undefined;
  setDraft: (kind: PatternKind, id: string, rows: TimelineRow[]) => void;
  clearDraft: (kind: PatternKind, id: string) => void;
  edits: Record<string, TimelineRow[]>;
  setEdits: Dispatch<SetStateAction<Record<string, TimelineRow[]>>>;
  meta: Record<Section, SectionMeta>;
  setMeta: Dispatch<SetStateAction<Record<Section, SectionMeta>>>;
  openPicker: string | null;
  setOpenPicker: Dispatch<SetStateAction<string | null>>;
}

export function useBarWorkspace(): BarWorkspaceState {
  const [timelineLength, setTimelineLength] = useState<TimelineLength>(16);
  const [rowSizes, setRowSizes] = useState<Record<PatternKind, RowSize>>({
    beat: "normal",
    pad: "normal",
  });
  const [drafts, setDrafts] = useState<Record<string, TimelineRow[]>>({});
  const [edits, setEdits] = useState<Record<string, TimelineRow[]>>({});
  const [meta, setMeta] = useState<Record<Section, SectionMeta>>(initialMeta);
  const [openPicker, setOpenPicker] = useState<string | null>(null);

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
    edits,
    setEdits,
    meta,
    setMeta,
    openPicker,
    setOpenPicker,
  };
}
