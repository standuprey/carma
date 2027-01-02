import { useRef, type PointerEvent as ReactPointerEvent } from "react";
import type { LibrarySound } from "../state/library";
import { parseDurationLabel, WAV_SAMPLE_RATE, type WavSelection } from "../state/wav";
import "../rec/wavEditor.css";

interface SoundWaveformProps {
  sound: LibrarySound | null;
  selection?: WavSelection | null;
  onSelectionChange?: (selection: WavSelection | null) => void;
}

export default function SoundWaveform({ sound, selection, onSelectionChange }: SoundWaveformProps) {
  const boxRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ startTime: number; rectWidth: number } | null>(null);
  const edgeRef = useRef<{
    edge: "start" | "end";
    startX: number;
    startTime: number;
    rectWidth: number;
  } | null>(null);
  const duration = sound ? Math.max(0, parseDurationLabel(sound.duration)) : 0;

  if (!sound) {
    return (
      <div className="sound-wave empty">
        <svg viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
          <path d="M0 12 L120 12" />
        </svg>
      </div>
    );
  }

  const round = (value: number) => Math.round(value * 1000) / 1000;
  const timeAt = (clientX: number, rect: DOMRect) => {
    const fraction = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return round(fraction * duration);
  };

  const beginSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!onSelectionChange || duration <= 0 || event.button !== 0) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const time = timeAt(event.clientX, rect);
    dragRef.current = { startTime: time, rectWidth: rect.width };
    onSelectionChange({ start: time, end: time });
  };
  const moveSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragRef.current || !onSelectionChange) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const time = timeAt(event.clientX, rect);
    onSelectionChange({
      start: Math.min(dragRef.current.startTime, time),
      end: Math.max(dragRef.current.startTime, time),
    });
  };
  const endSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    dragRef.current = null;
    if (!drag || !onSelectionChange) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    if (Math.abs(timeAt(event.clientX, rect) - drag.startTime) <= 1 / WAV_SAMPLE_RATE) {
      onSelectionChange(null);
    }
  };
  const beginEdge = (event: ReactPointerEvent<HTMLButtonElement>, edge: "start" | "end") => {
    if (!onSelectionChange || !selection) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = boxRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    edgeRef.current = { edge, startX: event.clientX, startTime: selection[edge], rectWidth: rect.width };
  };
  const moveEdge = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const edgeDrag = edgeRef.current;
    if (!edgeDrag || !selection || !onSelectionChange) return;
    event.stopPropagation();
    const delta = ((event.clientX - edgeDrag.startX) / edgeDrag.rectWidth) * duration;
    const value = round(Math.max(0, Math.min(duration, edgeDrag.startTime + delta)));
    const next = { ...selection, [edgeDrag.edge]: value };
    if (next.end > next.start) onSelectionChange(next);
  };
  const endEdge = (event: ReactPointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    edgeRef.current = null;
  };

  const hasSelection = Boolean(selection && selection.end > selection.start);
  return (
    <div
      ref={boxRef}
      className="sound-wave"
      onPointerDown={beginSelection}
      onPointerMove={moveSelection}
      onPointerUp={endSelection}
      onPointerCancel={endSelection}
    >
      <svg viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
        <path d={sound.waveform} />
      </svg>
      {hasSelection && selection && (
        <div
          className="wav-selection"
          style={{
            left: `${(selection.start / duration) * 100}%`,
            width: `${((selection.end - selection.start) / duration) * 100}%`,
          }}
        >
          <span className="region-tag">
            Selection · {Math.round((selection.end - selection.start) * WAV_SAMPLE_RATE)} frames
          </span>
          <button
            type="button"
            className="handle left"
            aria-label="Selection start handle"
            onPointerDown={(event) => beginEdge(event, "start")}
            onPointerMove={moveEdge}
            onPointerUp={endEdge}
            onPointerCancel={endEdge}
          />
          <button
            type="button"
            className="handle right"
            aria-label="Selection end handle"
            onPointerDown={(event) => beginEdge(event, "end")}
            onPointerMove={moveEdge}
            onPointerUp={endEdge}
            onPointerCancel={endEdge}
          />
        </div>
      )}
      <span className="wave-duration" aria-label="Sound duration">{sound.duration}</span>
    </div>
  );
}
