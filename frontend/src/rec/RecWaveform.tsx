import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { formatRecTime, type RecAudio } from "../state/rec";
import type { WavSelection } from "../state/wav";
import { useKeymap } from "../input/keymap";

interface RecWaveformProps {
  audio: RecAudio | null;
  onUpdateRegion?: (id: string, patch: { start?: number; end?: number; selected?: boolean }) => void;
  onAddRegionAt?: (seconds: number) => void;
  selection?: WavSelection | null;
  onSelectionChange?: (selection: WavSelection | null) => void;
}

const MIN_ZOOM = 1;
const SAMPLE_RATE = 48000;
const MIN_VISIBLE_SAMPLES = 16;

export default function RecWaveform({ audio, onUpdateRegion, onAddRegionAt, selection, onSelectionChange }: RecWaveformProps) {
  const [zoom, setZoom] = useState(1);
  const [viewStart, setViewStart] = useState(0);
  const total = audio && audio.durationSeconds > 0 ? audio.durationSeconds : 12;
  const visibleDuration = total / zoom;
  const totalSamples = Math.max(1, Math.round(total * SAMPLE_RATE));
  const maxZoom = Math.max(MIN_ZOOM, totalSamples / MIN_VISIBLE_SAMPLES);
  const visibleSamples = Math.max(1, Math.round(visibleDuration * SAMPLE_RATE));

  const zoomBy = (factor: number) => {
    const nextZoom = Math.min(maxZoom, Math.max(MIN_ZOOM, zoom * factor));
    if (nextZoom === zoom) return;
    const centerTime = viewStart + visibleDuration / 2;
    const nextVisible = total / nextZoom;
    setZoom(nextZoom);
    setViewStart(Math.min(Math.max(0, centerTime - nextVisible / 2), Math.max(0, total - nextVisible)));
  };
  const resetZoom = () => {
    setZoom(1);
    setViewStart(0);
  };

  useEffect(() => {
    setZoom(1);
    setViewStart(0);
  }, [audio?.durationSeconds]);

  const waveBoxRef = useRef<HTMLDivElement>(null);
  const selectionDrag = useRef<{ startTime: number; rectWidth: number; visible: number } | null>(null);
  const selectionEdgeDrag = useRef<{
    edge: "start" | "end";
    startX: number;
    startTime: number;
    rectWidth: number;
    visible: number;
  } | null>(null);
  const drag = useRef<{
    id: string;
    edge: "start" | "end";
    startX: number;
    startTime: number;
    rectWidth: number;
    visible: number;
  } | null>(null);

  useKeymap(
    audio
      ? [
          { keys: ["z", "i"], label: "Zoom waveform in", run: () => zoomBy(1.5) },
          { keys: ["z", "o"], label: "Zoom waveform out", run: () => zoomBy(1 / 1.5) },
          { keys: ["z", "f"], label: "Fit waveform", run: resetZoom },
          { keys: ["+"], label: "Zoom waveform in (alias)", run: () => zoomBy(1.5) },
          { keys: ["-"], label: "Zoom waveform out (alias)", run: () => zoomBy(1 / 1.5) },
          { keys: ["0"], label: "Fit waveform (alias)", run: resetZoom },
        ]
      : [],
  );

  if (!audio) {
    return (
      <div className="wave-stage">
        <div className="wave-box empty">
          <div className="empty-wave-copy">
            <strong>No audio selected</strong>
            <span>Open an audio from Lib, press Rec to create a new take, or import a file.</span>
          </div>
        </div>
      </div>
    );
  }

  const formatWaveTime = (seconds: number) =>
    visibleDuration < 1 ? `${seconds.toFixed(visibleDuration < 0.01 ? 5 : 4)}s` : formatRecTime(seconds);
  const rulerLabels = Array.from({ length: 5 }, (_, index) =>
    formatWaveTime(viewStart + (visibleDuration * index) / 4),
  );

  const beginDrag = (event: ReactPointerEvent<HTMLButtonElement>, id: string, edge: "start" | "end", startTime: number) => {
    event.preventDefault();
    event.stopPropagation();
    const rectWidth = waveBoxRef.current?.getBoundingClientRect().width ?? 0;
    if (rectWidth <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { id, edge, startX: event.clientX, startTime, rectWidth, visible: visibleDuration };
  };

  const moveDrag = (event: ReactPointerEvent<HTMLButtonElement>) => {
    if (!drag.current || !onUpdateRegion) return;
    const { id, edge, startX, startTime, rectWidth, visible } = drag.current;
    const delta = ((event.clientX - startX) / rectWidth) * visible;
    const value = Math.max(0, Math.min(total, startTime + delta));
    onUpdateRegion(id, { [edge]: Math.round(value * 100) / 100 });
  };

  const endDrag = () => {
    drag.current = null;
  };

  const nudgeHandle = (event: KeyboardEvent<HTMLButtonElement>, id: string, edge: "start" | "end", startTime: number) => {
    if (!onUpdateRegion) return;
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
      event.preventDefault();
      const delta = event.key === "ArrowRight" ? 0.1 : -0.1;
      const value = Math.max(0, Math.min(total, startTime + delta));
      onUpdateRegion(id, { [edge]: Math.round(value * 100) / 100 });
    }
  };

  const roundTime = (value: number) => Math.round(value * 1000) / 1000;
  const timeFromEvent = (event: ReactPointerEvent<HTMLDivElement>, rect: DOMRect) => {
    const fraction = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
    return roundTime(Math.min(total, Math.max(0, viewStart + fraction * visibleDuration)));
  };
  const beginSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!onSelectionChange || audio.chopping || event.button !== 0) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const time = timeFromEvent(event, rect);
    selectionDrag.current = { startTime: time, rectWidth: rect.width, visible: visibleDuration };
    onSelectionChange({ start: time, end: time });
  };
  const moveSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!selectionDrag.current || !onSelectionChange) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const time = timeFromEvent(event, rect);
    const start = Math.min(selectionDrag.current.startTime, time);
    const end = Math.max(selectionDrag.current.startTime, time);
    onSelectionChange({ start, end });
  };
  const endSelection = (event: ReactPointerEvent<HTMLDivElement>) => {
    const dragState = selectionDrag.current;
    selectionDrag.current = null;
    if (!dragState || !onSelectionChange) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0) return;
    const time = timeFromEvent(event, rect);
    if (Math.abs(time - dragState.startTime) <= 1 / SAMPLE_RATE) onSelectionChange(null);
  };
  const beginSelectionEdge = (event: ReactPointerEvent<HTMLButtonElement>, edge: "start" | "end") => {
    if (!onSelectionChange || !selection) return;
    event.preventDefault();
    event.stopPropagation();
    const rect = waveBoxRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    selectionEdgeDrag.current = {
      edge,
      startX: event.clientX,
      startTime: selection[edge],
      rectWidth: rect.width,
      visible: visibleDuration,
    };
  };
  const moveSelectionEdge = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const dragState = selectionEdgeDrag.current;
    if (!dragState || !selection || !onSelectionChange) return;
    event.stopPropagation();
    const delta = ((event.clientX - dragState.startX) / dragState.rectWidth) * dragState.visible;
    const value = roundTime(Math.min(total, Math.max(0, dragState.startTime + delta)));
    const next = { ...selection, [dragState.edge]: value };
    if (next.end > next.start) onSelectionChange(next);
  };
  const endSelectionEdge = (event: ReactPointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    selectionEdgeDrag.current = null;
  };

  return (
    <div className={`wave-stage${audio.chopping ? " chopping" : ""}`}>
      <div className="wave-toolbar">
        <div className="wave-ruler" aria-hidden="true">
          {rulerLabels.map((label, index) => (
            <span key={`${label}-${index}`}>{label}</span>
          ))}
        </div>
        <div className="wave-zoom-controls" role="group" aria-label="Waveform zoom controls">
          <button type="button" onClick={() => zoomBy(1 / 1.5)} disabled={zoom <= MIN_ZOOM} aria-label="Zoom out">
            −
          </button>
          <span className="wave-zoom-value" aria-label="Waveform zoom">{Number(zoom.toFixed(1))}×</span>
          <button type="button" onClick={() => zoomBy(1.5)} disabled={zoom >= maxZoom} aria-label="Zoom in">
            +
          </button>
          <button type="button" className="wave-fit" onClick={resetZoom} disabled={zoom <= MIN_ZOOM} aria-label="Reset waveform zoom">
            Fit
          </button>
        </div>
      </div>
      <div
        ref={waveBoxRef}
        className={`wave-box${audio.recording ? " recording" : ""}${audio.chopping ? " chop-box" : ""}`}
        onPointerDown={beginSelection}
        onPointerMove={moveSelection}
        onPointerUp={endSelection}
        onPointerCancel={endSelection}
        onDoubleClick={(event) => {
          if (!audio.chopping || !onAddRegionAt) return;
          const rect = event.currentTarget.getBoundingClientRect();
          if (rect.width <= 0) return;
          const seconds =
            viewStart +
            Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)) * visibleDuration;
          onAddRegionAt(Math.round(Math.min(total, Math.max(0, seconds)) * 10) / 10);
        }}
      >
        <svg
          className="waveform"
          viewBox={`${(viewStart / total) * 120} 0 ${(visibleDuration / total) * 120} 24`}
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <path className="wave-fill" d={audio.waveform} />
          <path className="wave-line" d={audio.waveform} />
        </svg>
        {selection && selection.end > selection.start && !audio.chopping && (
          <div
            className="wav-selection"
            style={{
              left: `${((selection.start - viewStart) / visibleDuration) * 100}%`,
              width: `${((selection.end - selection.start) / visibleDuration) * 100}%`,
            }}
          >
            <span className="region-tag">
              Selection · {Math.round((selection.end - selection.start) * SAMPLE_RATE)} frames
            </span>
            <button
              type="button"
              className="handle left"
              aria-label="Selection start handle"
              onPointerDown={(event) => beginSelectionEdge(event, "start")}
              onPointerMove={moveSelectionEdge}
              onPointerUp={endSelectionEdge}
              onPointerCancel={endSelectionEdge}
            />
            <button
              type="button"
              className="handle right"
              aria-label="Selection end handle"
              onPointerDown={(event) => beginSelectionEdge(event, "end")}
              onPointerMove={moveSelectionEdge}
              onPointerUp={endSelectionEdge}
              onPointerCancel={endSelectionEdge}
            />
          </div>
        )}
        {audio.chopping &&
          audio.regions.map((region, index) => {
            if (region.end < viewStart || region.start > viewStart + visibleDuration) return null;
            const left = ((region.start - viewStart) / visibleDuration) * 100;
            const width = ((region.end - region.start) / visibleDuration) * 100;
            return (
              <div
                key={region.id}
                className={`chop-region${region.selected ? " selected" : ""}`}
                style={{ left: `${left}%`, width: `${width}%` }}
                onClick={(event) => {
                  event.stopPropagation();
                  if (!region.selected) onUpdateRegion?.(region.id, { selected: true });
                }}
              >
                <span className="region-tag">Chop {index + 1}</span>
                <button
                  type="button"
                  className="handle left"
                  aria-label={`Chop ${index + 1} start handle`}
                  onPointerDown={(event) => beginDrag(event, region.id, "start", region.start)}
                  onPointerMove={moveDrag}
                  onPointerUp={endDrag}
                  onPointerCancel={endDrag}
                  onKeyDown={(event) => nudgeHandle(event, region.id, "start", region.start)}
                />
                <button
                  type="button"
                  className="handle right"
                  aria-label={`Chop ${index + 1} end handle`}
                  onPointerDown={(event) => beginDrag(event, region.id, "end", region.end)}
                  onPointerMove={moveDrag}
                  onPointerUp={endDrag}
                  onPointerCancel={endDrag}
                  onKeyDown={(event) => nudgeHandle(event, region.id, "end", region.end)}
                />
              </div>
            );
          })}
        {audio.recording && <span className="rec-cursor" aria-hidden="true" />}
        <span className="wave-duration">
          {zoom > MIN_ZOOM
            ? `${formatWaveTime(viewStart)} – ${formatWaveTime(viewStart + visibleDuration)} · ${visibleSamples} samples`
            : audio.duration}
        </span>
      </div>
      {zoom > MIN_ZOOM && (
        <input
          type="range"
          className="wave-pan"
          aria-label="Waveform position"
          min={0}
          max={Math.max(0, total - visibleDuration)}
          step={Math.max(1 / SAMPLE_RATE, visibleDuration / 100)}
          value={viewStart}
          onChange={(event) => setViewStart(Number(event.currentTarget.value))}
        />
      )}
    </div>
  );
}
