export type WavOpName =
  | "normalize"
  | "gain"
  | "fade"
  | "trim"
  | "reverse"
  | "pitch-shift"
  | "time-stretch"
  | "fn";

export interface WavOperation {
  name: WavOpName;
  label: string;
  hasParams: boolean;
}

export const WAV_OPERATIONS: WavOperation[] = [
  { name: "normalize", label: "Normalize", hasParams: true },
  { name: "gain", label: "Gain", hasParams: true },
  { name: "fade", label: "Fade", hasParams: true },
  { name: "trim", label: "Trim", hasParams: false },
  { name: "reverse", label: "Reverse", hasParams: false },
  { name: "pitch-shift", label: "Pitch shift", hasParams: true },
  { name: "time-stretch", label: "Time stretch", hasParams: true },
  { name: "fn", label: "Formula", hasParams: true },
];

export interface WavSelection {
  start: number;
  end: number;
}

export interface WavParams {
  peak?: string;
  gain?: string;
  direction?: "in" | "out";
  semitones?: string;
  preserveDuration?: boolean;
  factor?: string;
  expr?: string;
}

export interface WavOpDocument {
  op: WavOpName;
  region: { start: number; end: number };
  params: Record<string, unknown>;
}

export interface WavOpsDocument {
  ops: WavOpDocument[];
}

export interface WavApplyArgs {
  media: string;
  waveform: string;
  durationSeconds: number;
  ops: WavOpsDocument;
  src?: string;
  dst?: string;
}

export interface WavFileInfo {
  waveform: string;
  duration: string;
  durationSeconds: number;
  frames: number;
  sampleRate: number;
  channels: number;
}

export interface WavApplyResult extends WavFileInfo {
  dst?: string;
}

export const WAV_SAMPLE_RATE = 48000;

export function formatWavDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  const minutes = Math.floor(total / 60);
  const rest = total % 60;
  return `${minutes}:${String(rest).padStart(2, "0")}`;
}

export function parseDurationLabel(label: string): number {
  const match = /^(\d+):(\d+(?:\.\d+)?)$/.exec(label.trim());
  if (!match) return 0;
  return Number(match[1]) * 60 + Number(match[2]);
}

export function defaultWavParams(op: WavOpName): WavParams {
  switch (op) {
    case "normalize":
      return { peak: "1.0" };
    case "gain":
      return { gain: "1.0" };
    case "fade":
      return { direction: "in" };
    case "pitch-shift":
      return { semitones: "0", preserveDuration: true };
    case "time-stretch":
      return { factor: "1.0" };
    case "fn":
      return { expr: "" };
    default:
      return {};
  }
}

function finiteNumber(value: string | undefined): number | null {
  if (value === undefined || value.trim() === "") return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

export function wavParamsComplete(op: WavOpName, params: WavParams): boolean {
  switch (op) {
    case "normalize": {
      const peak = finiteNumber(params.peak);
      return peak !== null && peak > 0 && peak <= 1;
    }
    case "gain":
      return finiteNumber(params.gain) !== null;
    case "fade":
      return params.direction === "in" || params.direction === "out";
    case "pitch-shift":
      return finiteNumber(params.semitones) !== null;
    case "time-stretch": {
      const factor = finiteNumber(params.factor);
      return factor !== null && factor > 0;
    }
    case "fn":
      return (params.expr ?? "").trim().length > 0;
    default:
      return true;
  }
}

export function wavSelectionFrames(
  selection: WavSelection | null,
  durationSeconds: number,
): { startFrame: number; endFrame: number; frames: number } | null {
  if (!selection || selection.end <= selection.start) return null;
  const totalFrames = Math.max(1, Math.round(durationSeconds * WAV_SAMPLE_RATE));
  const startFrame = Math.max(0, Math.min(totalFrames, Math.round(selection.start * WAV_SAMPLE_RATE)));
  const endFrame = Math.max(0, Math.min(totalFrames, Math.round(selection.end * WAV_SAMPLE_RATE)));
  if (endFrame <= startFrame) return null;
  return { startFrame, endFrame, frames: endFrame - startFrame };
}

export function wavOpDocument(
  op: WavOpName,
  selection: WavSelection,
  params: WavParams,
  durationSeconds: number,
): WavOpDocument {
  const region = wavSelectionFrames(selection, durationSeconds);
  if (!region) throw new Error("op[0]: invalid region: selection is empty");
  const base = { start: region.startFrame, end: region.endFrame };
  switch (op) {
    case "normalize":
      return { op, region: base, params: { peak: Number(params.peak) } };
    case "gain":
      return { op, region: base, params: { gain: Number(params.gain) } };
    case "fade":
      return { op, region: base, params: { direction: params.direction ?? "in" } };
    case "pitch-shift":
      return {
        op,
        region: base,
        params: {
          semitones: Number(params.semitones),
          preserve_duration: params.preserveDuration ?? true,
        },
      };
    case "time-stretch":
      return { op, region: base, params: { factor: Number(params.factor) } };
    case "fn":
      return { op, region: base, params: { expr: params.expr ?? "" } };
    default:
      return { op, region: base, params: {} };
  }
}
