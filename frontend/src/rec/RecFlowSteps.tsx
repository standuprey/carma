import type { ChangeEvent, Dispatch } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import RecCaptureBar from "./RecCaptureBar";

interface RecFlowStepsProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecFlowSteps({ audio, dispatch }: RecFlowStepsProps) {
  const chopping = Boolean(audio?.chopping);
  const selectedCount = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;

  const handleImport = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    if (file) dispatch({ type: "recImportAudio", name: file.name });
    event.currentTarget.value = "";
  };

  const captureState = audio ? "done" : "active";
  const chopState = chopping ? "done" : audio ? "active" : "locked";
  const saveState = chopping ? "active" : "locked";

  return (
    <ol className="rec-flow" aria-label="Audio flow">
      <li
        className={`rec-step ${captureState}`}
        aria-current={captureState === "active" ? "step" : undefined}
      >
        <div className="rec-step-head">
          <span className="rec-step-badge">1</span>
          <div>
            <h3>Capture</h3>
            <p>{audio ? `${audio.name} · ${audio.duration}` : "Record or import audio"}</p>
          </div>
        </div>
        <div className="rec-step-actions">
          <button
            type="button"
            className={`record-btn${audio?.recording ? " active" : ""}`}
            aria-label={audio?.recording ? "Stop recording" : "Start recording"}
            disabled={chopping}
            onClick={() => dispatch({ type: "recStartOrStop" })}
          >
            <span className="rec-dot" aria-hidden="true" />
            {audio?.recording ? "Stop" : "Rec"}
          </button>
          <label className={`btn import-btn${chopping ? " disabled" : ""}`}>
            <input
              className="state"
              type="file"
              accept="audio/*"
              aria-label="Import audio file"
              disabled={chopping}
              onChange={handleImport}
            />
            Import
          </label>
        </div>
        <RecCaptureBar />
      </li>

      <li className={`rec-step ${chopState}`} aria-current={chopState === "active" ? "step" : undefined}>
        <div className="rec-step-head">
          <span className="rec-step-badge">2</span>
          <div>
            <h3>Chop</h3>
            <p>
              {chopping
                ? `${audio?.regions.length ?? 0} regions · ${selectedCount} selected`
                : audio
                  ? "Set chop regions"
                  : "Capture audio first"}
            </p>
          </div>
        </div>
        <div className="rec-step-actions">
          <button
            type="button"
            className={`tool-btn chop${chopping ? " active" : ""}`}
            disabled={!audio || chopping}
            onClick={() => dispatch({ type: "recEnterChop" })}
          >
            Chop
          </button>
        </div>
      </li>

      <li className={`rec-step ${saveState}`} aria-current={saveState === "active" ? "step" : undefined}>
        <div className="rec-step-head">
          <span className="rec-step-badge">3</span>
          <div>
            <h3>Save sounds</h3>
            <p>{chopping ? `${selectedCount} selected ${selectedCount === 1 ? "chop" : "chops"}` : "Chop audio first"}</p>
          </div>
        </div>
        <div className="rec-step-actions">
          <button
            type="button"
            className="btn primary"
            aria-label="Save chops as sounds"
            disabled={!chopping || selectedCount === 0}
            onClick={() => dispatch({ type: "recSaveChops" })}
          >
            {chopping ? `Save ${selectedCount} ${selectedCount === 1 ? "chop" : "chops"}` : "Save sounds"}
          </button>
          <button
            type="button"
            className="btn ghost"
            disabled={!chopping}
            onClick={() => dispatch({ type: "recCancelChop" })}
          >
            Cancel
          </button>
        </div>
      </li>
    </ol>
  );
}
