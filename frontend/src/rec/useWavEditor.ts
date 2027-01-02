import { useEffect, useRef, useState } from "react";
import { useKeymap } from "../input/keymap";
import { formatRecTime } from "../state/rec";
import {
  applyWavOps,
  defaultWavParams,
  WAV_OPERATIONS,
  wavOpDocument,
  wavParamsComplete,
  wavSelectionFrames,
  type WavApplyResult,
  type WavOpName,
  type WavParams,
  type WavSelection,
} from "../state/wav";

export interface WavEditor {
  selection: WavSelection | null;
  setSelection: (selection: WavSelection | null) => void;
  activeOp: WavOpName | null;
  params: WavParams;
  error: string | null;
  applying: boolean;
  canApply: boolean;
  selectionFrames: { startFrame: number; endFrame: number; frames: number } | null;
  summary: string;
  selectOp: (op: WavOpName) => void;
  setParam: (key: keyof WavParams, value: string | boolean) => void;
  applyActive: () => void;
  moveSelectionEdge: (edge: "start" | "end", delta: number) => void;
}

interface UseWavEditorOptions {
  media: string;
  waveform: string;
  durationSeconds: number;
  enabled: boolean;
  keymap?: boolean;
  resetKey: string;
  onApplied: (result: WavApplyResult) => void;
}

function clampSelection(selection: WavSelection | null, duration: number): WavSelection | null {
  if (!selection) return null;
  const max = Math.max(0, duration);
  const start = Math.max(0, Math.min(max, selection.start));
  const end = Math.max(0, Math.min(max, selection.end));
  if (end <= start) return null;
  return { start, end };
}

export function useWavEditor({
  media,
  waveform,
  durationSeconds,
  enabled,
  keymap = false,
  resetKey,
  onApplied,
}: UseWavEditorOptions): WavEditor {
  const [selection, setSelection] = useState<WavSelection | null>(null);
  const [activeOp, setActiveOp] = useState<WavOpName | null>(null);
  const [params, setParams] = useState<WavParams>({});
  const [error, setError] = useState<string | null>(null);
  const [applying, setApplying] = useState(false);
  const onAppliedRef = useRef(onApplied);
  onAppliedRef.current = onApplied;

  useEffect(() => {
    setSelection(null);
    setActiveOp(null);
    setParams({});
    setError(null);
    setApplying(false);
  }, [resetKey]);

  const selectionFrames = wavSelectionFrames(selection, durationSeconds);

  const runOp = async (op: WavOpName, opParams: WavParams, current: WavSelection) => {
    if (applying) return;
    setApplying(true);
    setError(null);
    try {
      const doc = wavOpDocument(op, current, opParams, durationSeconds);
      const result = await applyWavOps({
        media,
        waveform,
        durationSeconds,
        ops: { ops: [doc] },
      });
      setApplying(false);
      setActiveOp(null);
      setParams({});
      setSelection((previous) => {
        if (!previous) return previous;
        if (op === "trim") return { start: 0, end: result.durationSeconds };
        return clampSelection(previous, result.durationSeconds);
      });
      onAppliedRef.current(result);
    } catch (caught) {
      setApplying(false);
      const raw = caught instanceof Error ? caught.message : String(caught);
      setError(/op\[\d+\]/.test(raw) ? raw : `op[0]: ${raw}`);
    }
  };

  const selectOp = (op: WavOpName) => {
    if (!enabled || !selection || !selectionFrames || applying) return;
    const meta = WAV_OPERATIONS.find((item) => item.name === op);
    if (!meta) return;
    setError(null);
    if (!meta.hasParams) {
      void runOp(op, {}, selection);
      return;
    }
    setActiveOp(op);
    setParams(defaultWavParams(op));
  };

  const applyActive = () => {
    if (!enabled || !activeOp || !selection || !selectionFrames || applying) return;
    if (!wavParamsComplete(activeOp, params)) return;
    void runOp(activeOp, params, selection);
  };

  const moveSelectionEdge = (edge: "start" | "end", delta: number) => {
    setSelection((previous) => {
      if (!previous || !enabled) return previous;
      const rounded = Math.round((previous[edge] + delta) * 100) / 100;
      let start = edge === "start" ? rounded : previous.start;
      let end = edge === "end" ? rounded : previous.end;
      start = Math.max(0, Math.min(durationSeconds, start));
      end = Math.max(0, Math.min(durationSeconds, end));
      if (end <= start) {
        if (edge === "start") start = Math.max(0, end - 0.01);
        else end = Math.min(durationSeconds, start + 0.01);
      }
      return start < end ? { start: Math.round(start * 100) / 100, end: Math.round(end * 100) / 100 } : previous;
    });
  };

  useKeymap(
    keymap && selection
      ? [
          { keys: ["["], label: "Move Mold selection start left 0.1s", run: () => moveSelectionEdge("start", -0.1) },
          { keys: ["]"], label: "Move Mold selection start right 0.1s", run: () => moveSelectionEdge("start", 0.1) },
          { keys: ["shift+["], label: "Move Mold selection start left 1s", run: () => moveSelectionEdge("start", -1) },
          { keys: ["shift+]"], label: "Move Mold selection start right 1s", run: () => moveSelectionEdge("start", 1) },
          { keys: ["ctrl+["], label: "Move Mold selection start left 0.01s", run: () => moveSelectionEdge("start", -0.01) },
          { keys: ["ctrl+]"], label: "Move Mold selection start right 0.01s", run: () => moveSelectionEdge("start", 0.01) },
          { keys: [","], label: "Move Mold selection end left 0.1s", run: () => moveSelectionEdge("end", -0.1) },
          { keys: ["."], label: "Move Mold selection end right 0.1s", run: () => moveSelectionEdge("end", 0.1) },
        ]
      : [],
  );

  const canApply = Boolean(
    enabled && selectionFrames && activeOp && wavParamsComplete(activeOp, params) && !applying,
  );

  const summary = selectionFrames && selection
    ? `Selection ${formatRecTime(selection.start)} – ${formatRecTime(selection.end)} · ${selectionFrames.frames.toLocaleString("en-US")} frames`
    : "No selection · select a region on the waveform";

  return {
    selection,
    setSelection,
    activeOp,
    params,
    error,
    applying,
    canApply,
    selectionFrames,
    summary,
    selectOp,
    setParam: (key, value) => setParams((current) => ({ ...current, [key]: value }) as WavParams),
    applyActive,
    moveSelectionEdge,
  };
}
