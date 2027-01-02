import { formatRecTime } from "../state/rec";
import type { WavEditor } from "./useWavEditor";

export default function WavParamForm({ editor }: { editor: WavEditor }) {
  const { activeOp, params, selection, selectionFrames } = editor;
  if (!activeOp || !selection || !selectionFrames) return null;
  const title = {
    normalize: "Normalize",
    gain: "Gain",
    fade: "Fade",
    trim: "Trim",
    reverse: "Reverse",
    "pitch-shift": "Pitch shift",
    "time-stretch": "Time stretch",
    fn: "Formula",
  }[activeOp];
  const range =
    `Region ${formatRecTime(selection.start)} – ${formatRecTime(selection.end)}` +
    ` · frames ${selectionFrames.startFrame}–${selectionFrames.endFrame}`;

  return (
    <div className="wav-form">
      <div className="wav-form-head">
        <span className="wav-form-title">{title}</span>
        <span className="wav-form-range">{range}</span>
      </div>
      <div className="wav-form-fields">
        {activeOp === "normalize" && (
          <label className="op-field narrow">
            <span>Peak</span>
            <input
              type="text"
              aria-label="Peak"
              value={params.peak ?? ""}
              onChange={(event) => editor.setParam("peak", event.target.value)}
            />
          </label>
        )}
        {activeOp === "gain" && (
          <label className="op-field narrow">
            <span>Gain</span>
            <input
              type="text"
              aria-label="Gain"
              value={params.gain ?? ""}
              onChange={(event) => editor.setParam("gain", event.target.value)}
            />
          </label>
        )}
        {activeOp === "fade" && (
          <label className="op-field choice">
            <span>Direction</span>
            <select
              aria-label="Direction"
              value={params.direction ?? "in"}
              onChange={(event) => editor.setParam("direction", event.target.value)}
            >
              <option value="in">In</option>
              <option value="out">Out</option>
            </select>
          </label>
        )}
        {activeOp === "pitch-shift" && (
          <>
            <label className="op-field narrow">
              <span>Semitones</span>
              <input
                type="text"
                aria-label="Semitones"
                value={params.semitones ?? ""}
                onChange={(event) => editor.setParam("semitones", event.target.value)}
              />
            </label>
            <label className="op-check">
              <input
                type="checkbox"
                checked={params.preserveDuration ?? true}
                onChange={(event) => editor.setParam("preserveDuration", event.target.checked)}
              />
              <span>Preserve duration</span>
            </label>
          </>
        )}
        {activeOp === "time-stretch" && (
          <label className="op-field narrow">
            <span>Factor</span>
            <input
              type="text"
              aria-label="Factor"
              value={params.factor ?? ""}
              onChange={(event) => editor.setParam("factor", event.target.value)}
            />
          </label>
        )}
        {activeOp === "fn" && (
          <label className="op-field expression">
            <span>Expression</span>
            <input
              type="text"
              aria-label="Expression"
              placeholder="x * 0.5"
              value={params.expr ?? ""}
              onChange={(event) => editor.setParam("expr", event.target.value)}
            />
          </label>
        )}
        <button
          type="button"
          className="btn primary"
          disabled={!editor.canApply}
          onClick={() => editor.applyActive()}
        >
          Apply
        </button>
      </div>
    </div>
  );
}
