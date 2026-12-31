import { useRef, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import type { RecAudio } from "../state/rec";

interface RecWaveformProps {
  audio: RecAudio | null;
  onUpdateRegion?: (id: string, patch: { start?: number; end?: number; selected?: boolean }) => void;
  onAddRegionAt?: (seconds: number) => void;
}

const RULER = ["0:00", "0:03", "0:06", "0:09", "0:12"];

export default function RecWaveform({ audio, onUpdateRegion, onAddRegionAt }: RecWaveformProps) {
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

  const total = audio.durationSeconds > 0 ? audio.durationSeconds : 12;
  const waveBoxRef = useRef<HTMLDivElement>(null);
  const drag = useRef<{ id: string; edge: "start" | "end"; startX: number; startTime: number; rectWidth: number } | null>(null);

  const beginDrag = (event: ReactPointerEvent<HTMLButtonElement>, id: string, edge: "start" | "end", startTime: number) => {
    event.preventDefault();
    event.stopPropagation();
    const rectWidth = waveBoxRef.current?.getBoundingClientRect().width ?? 0;
    if (rectWidth <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { id, edge, startX: event.clientX, startTime, rectWidth };
  };

  const moveDrag = (event: ReactPointerEvent<HTMLButtonElement>) => {
    if (!drag.current || !onUpdateRegion) return;
    const { id, edge, startX, startTime, rectWidth } = drag.current;
    const delta = ((event.clientX - startX) / rectWidth) * total;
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

  return (
    <div className={`wave-stage${audio.chopping ? " chopping" : ""}`}>
      <div className="wave-ruler" aria-hidden="true">
        {RULER.map((label) => (
          <span key={label}>{label}</span>
        ))}
      </div>
      <div
        ref={waveBoxRef}
        className={`wave-box${audio.recording ? " recording" : ""}${audio.chopping ? " chop-box" : ""}`}
        onDoubleClick={(event) => {
          if (!audio.chopping || !onAddRegionAt) return;
          const rect = event.currentTarget.getBoundingClientRect();
          if (rect.width <= 0) return;
          const seconds = Math.max(0, Math.min(total, ((event.clientX - rect.left) / rect.width) * total));
          onAddRegionAt(Math.round(seconds * 10) / 10);
        }}
      >
        <svg className="waveform" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
          <path className="wave-fill" d={audio.waveform} />
          <path className="wave-line" d={audio.waveform} />
        </svg>
        {audio.chopping &&
          audio.regions.map((region, index) => {
            const left = (region.start / total) * 100;
            const width = ((region.end - region.start) / total) * 100;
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
        <span className="wave-duration">{audio.duration}</span>
      </div>
    </div>
  );
}
