import { registerFallback } from "../platform";
import {
  formatWavDuration,
  WAV_SAMPLE_RATE,
  type WavApplyArgs,
  type WavApplyResult,
  type WavOpDocument,
} from "./wavOps";

interface WavePoint {
  x: number;
  y: number;
}

function parseWaveform(waveform: string): WavePoint[] {
  const numbers = (waveform.match(/-?\d+(?:\.\d+)?/g) ?? []).map(Number);
  const points: WavePoint[] = [];
  for (let index = 0; index + 1 < numbers.length; index += 2) {
    points.push({ x: numbers[index], y: numbers[index + 1] });
  }
  return points;
}

function serializeWaveform(points: WavePoint[]): string {
  return points
    .map((point, index) => `${index === 0 ? "M" : "L"}${Number(point.x.toFixed(2))} ${Number(point.y.toFixed(2))}`)
    .join(" ");
}

function validExpression(expr: string): boolean {
  const text = expr.trim();
  if (text.length === 0 || /[^0-9a-zA-Z_+\-*/().,\s]/.test(text)) return false;
  let depth = 0;
  for (const char of text) {
    if (char === "(") depth += 1;
    if (char === ")") depth -= 1;
    if (depth < 0) return false;
  }
  if (depth !== 0 || /[+\-*/,\s]$/.test(text)) return false;
  return true;
}

function validateOp(op: WavOpDocument, totalFrames: number): string | null {
  const { start, end } = op.region;
  if (!Number.isInteger(start) || !Number.isInteger(end) || start < 0 || start >= end || end > totalFrames) {
    return `op[0]: region ${start}..${end} is outside 0..${totalFrames} frames`;
  }
  const p = op.params;
  if (op.op === "gain" && typeof p.gain !== "number") return 'op[0]: gain requires a finite numeric "gain"';
  if (op.op === "normalize" && (typeof p.peak !== "number" || p.peak <= 0 || p.peak > 1)) {
    return "op[0]: peak must be a finite number in (0,1]";
  }
  if (op.op === "fade" && p.direction !== "in" && p.direction !== "out") {
    return 'op[0]: fade requires "direction" of "in" or "out"';
  }
  if (op.op === "pitch-shift" && typeof p.semitones !== "number") {
    return 'op[0]: pitch-shift requires finite numeric "semitones"';
  }
  if (
    op.op === "pitch-shift" &&
    p.preserve_duration !== undefined &&
    typeof p.preserve_duration !== "boolean"
  ) {
    return "op[0]: preserve_duration must be a boolean";
  }
  if (op.op === "time-stretch" && (typeof p.factor !== "number" || p.factor <= 0)) {
    return "op[0]: factor must be a finite number > 0";
  }
  if (op.op === "fn" && (typeof p.expr !== "string" || !validExpression(p.expr))) {
    return "op[0]: invalid expression";
  }
  return null;
}

function transformedWaveform(waveform: string, op: WavOpDocument, totalFrames: number): string {
  const points = parseWaveform(waveform);
  if (points.length === 0) return waveform;
  const maxX = Math.max(...points.map((point) => point.x)) || 1;
  const start = op.region.start / totalFrames;
  const end = op.region.end / totalFrames;
  const inside = (point: WavePoint) => point.x / maxX >= start && point.x / maxX <= end;
  const params = op.params;

  if (op.op === "trim") {
    const ratio = Math.max(0.0001, end - start);
    const kept = points
      .filter(inside)
      .map((point) => ({ x: ((point.x / maxX - start) / ratio) * 120, y: point.y }));
    return kept.length > 1 ? serializeWaveform(kept) : waveform;
  }
  if (op.op === "time-stretch") {
    const factor = Number(params.factor);
    return serializeWaveform(points.map((point) => ({ x: point.x / factor, y: point.y })));
  }
  if (op.op === "normalize") {
    const maxAmp = Math.max(...points.filter(inside).map((point) => Math.abs(point.y - 12)), 1);
    const scale = (Number(params.peak) * 12) / maxAmp;
    return serializeWaveform(
      points.map((point) => (inside(point) ? { x: point.x, y: 12 + (point.y - 12) * scale } : point)),
    );
  }
  if (op.op === "reverse") {
    const indices = points.map((point, index) => ({ point, index })).filter(({ point }) => inside(point));
    const ys = indices.map(({ point }) => point.y).reverse();
    const next = points.map((point) => ({ ...point }));
    indices.forEach(({ index }, order) => {
      next[index].y = ys[order];
    });
    return serializeWaveform(next);
  }
  if (op.op === "fade") {
    const out = params.direction === "out";
    return serializeWaveform(
      points.map((point) => {
        if (!inside(point)) return point;
        const progress = end > start ? (point.x / maxX - start) / (end - start) : 1;
        const factor = out ? 1 - progress : progress;
        return { x: point.x, y: 12 + (point.y - 12) * factor };
      }),
    );
  }
  if (op.op === "gain" || op.op === "pitch-shift") {
    const factor =
      op.op === "gain" ? Number(params.gain) : Math.max(0.1, 1 + Number(params.semitones) / 120);
    return serializeWaveform(
      points.map((point) => (inside(point) ? { x: point.x, y: 12 + (point.y - 12) * factor } : point)),
    );
  }
  return serializeWaveform(
    points.map((point) => (inside(point) ? { x: point.x, y: 12 + (point.y - 12) * 0.5 } : point)),
  );
}

function applyFallback(args: WavApplyArgs): WavApplyResult {
  const totalFrames = Math.max(1, Math.round(args.durationSeconds * WAV_SAMPLE_RATE));
  const op = args.ops?.ops?.[0];
  if (!op) throw new Error("op[0]: expected one operation");
  const error = validateOp(op, totalFrames);
  if (error) throw new Error(error);
  const region = op.region;
  let durationSeconds = args.durationSeconds;
  if (op.op === "trim") durationSeconds = (region.end - region.start) / WAV_SAMPLE_RATE;
  if (op.op === "time-stretch") durationSeconds = args.durationSeconds * Number(op.params.factor);
  if (op.op === "pitch-shift" && op.params.preserve_duration === false) {
    const ratio = 2 ** (Number(op.params.semitones) / 12);
    const regionFrames = region.end - region.start;
    const newRegionFrames = Math.max(1, Math.round(regionFrames / ratio));
    durationSeconds = (totalFrames + newRegionFrames - regionFrames) / WAV_SAMPLE_RATE;
  }
  const frames = Math.max(1, Math.round(durationSeconds * WAV_SAMPLE_RATE));
  return {
    waveform: transformedWaveform(args.waveform, op, totalFrames),
    duration: formatWavDuration(durationSeconds),
    durationSeconds,
    frames,
    sampleRate: WAV_SAMPLE_RATE,
    channels: 2,
  };
}

export function registerWavFallback(): void {
  registerFallback("wav_apply", (args) => {
    const request = (args?.request ?? args) as unknown as WavApplyArgs;
    return applyFallback(request);
  });
  registerFallback("wav_info", (args) => {
    const path = String(args?.path ?? "");
    return {
      waveform: "M0 12 L120 12",
      duration: "0:00",
      durationSeconds: 0,
      frames: 0,
      sampleRate: WAV_SAMPLE_RATE,
      channels: 2,
      path,
    };
  });
}
