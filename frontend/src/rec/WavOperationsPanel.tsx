import { WAV_OPERATIONS } from "../state/wav";
import WavParamForm from "./WavParamForm";
import type { WavEditor } from "./useWavEditor";
import "./wavEditor.css";

interface WavOperationsPanelProps {
  editor: WavEditor;
  subject?: "Audio" | "Sound";
  headSummary?: "static" | "selection";
  onCancel?: () => void;
}

export default function WavOperationsPanel({
  editor,
  subject = "Audio",
  headSummary = "static",
  onCancel,
}: WavOperationsPanelProps) {
  const disabled = !editor.selectionFrames || editor.applying;
  return (
    <div className="wav-panel">
      <div className="wav-panel-head">
        <span>Mold operations</span>
        <span className="wav-panel-meta">
          {headSummary === "selection" ? editor.summary : "One operation on the selected region"}
          {onCancel && (
            <button type="button" className="btn ghost small" onClick={onCancel}>
              Cancel
            </button>
          )}
        </span>
      </div>

      <div className="wav-op-buttons" role="group" aria-label="Operations">
        {WAV_OPERATIONS.map((op) => (
          <button
            key={op.name}
            type="button"
            className={`wav-op-btn ${op.name}${editor.activeOp === op.name ? " active" : ""}`}
            disabled={disabled}
            onClick={() => editor.selectOp(op.name)}
          >
            {op.label}
          </button>
        ))}
      </div>

      {editor.error && (
        <div className="wav-error" role="alert">
          <div>
            <strong>Apply failed</strong>
            <code>{editor.error}</code>
            <br />
            {subject} and waveform are unchanged. No file was written.
          </div>
        </div>
      )}

      <WavParamForm editor={editor} />
      <p className="hint">
        Drag on the waveform to select a region; one operation applies to that region and writes a
        new {subject.toLowerCase()}. Frame positions are at 48 kHz.
      </p>
    </div>
  );
}
