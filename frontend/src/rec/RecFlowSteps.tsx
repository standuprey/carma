import type { ChangeEvent, Dispatch, ReactNode } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import RecCaptureBar from "./RecCaptureBar";

interface RecFlowStepsProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
  toolbar?: ReactNode;
  step: "capture" | "wav" | "chop";
  wavSummary?: string;
}

export default function RecFlowSteps({ audio, dispatch, toolbar, step: activeStep, wavSummary }: RecFlowStepsProps) {
  const selectedCount = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;
  const canUseAudioSteps = Boolean(audio && !audio.recording);

  const handleImport = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    if (file) dispatch({ type: "recImportAudio", name: file.name });
    event.currentTarget.value = "";
  };

  const captureState = activeStep === "capture" ? "active" : audio ? "done" : "locked";
  const wavState = activeStep === "wav" ? "active" : canUseAudioSteps ? "available" : "locked";
  const chopState = activeStep === "chop" ? "active" : canUseAudioSteps ? "available" : "locked";

  const chooseStep = (step: "capture" | "wav" | "chop") => {
    if (step === activeStep) return;
    if (step === "capture") {
      dispatch({ type: "recCancelChop" });
      return;
    }
    if (!canUseAudioSteps) return;
    if (step === "wav") dispatch({ type: "recOpenWav" });
    if (step === "chop") dispatch({ type: "recEnterChop" });
  };

  return (
    <div className="rec-flow-header">
      <div className="rec-flow-top">
        <div className="rec-flow-tabs" role="tablist" aria-label="Audio flow">
          <button
            type="button"
            role="tab"
            aria-selected={activeStep === "capture"}
            className={`rec-flow-tab ${captureState}`}
            onClick={() => chooseStep("capture")}
          >
            <span className="rec-flow-tab-step">1</span>
            <span>Capture</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeStep === "wav"}
            className={`rec-flow-tab ${wavState}`}
            disabled={!canUseAudioSteps}
            onClick={() => chooseStep("wav")}
          >
            <span className="rec-flow-tab-step">2</span>
            <span>Mold</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeStep === "chop"}
            className={`rec-flow-tab ${chopState}`}
            disabled={!canUseAudioSteps}
            onClick={() => chooseStep("chop")}
          >
            <span className="rec-flow-tab-step">3</span>
            <span>Chop</span>
          </button>
        </div>
        {toolbar}
      </div>

      <div className="rec-flow-state" aria-live="polite">
        {activeStep === "capture" ? (
          <div className="rec-flow-capture">
            <div className="rec-step-actions">
              <button
                type="button"
                className={`record-btn${audio?.recording ? " active" : ""}`}
                aria-label={audio?.recording ? "Stop recording" : "Start recording"}
                onClick={() => dispatch({ type: "recStartOrStop" })}
              >
                <span className="rec-dot" aria-hidden="true" />
                {audio?.recording ? "Stop" : "Rec"}
              </button>
              <label className="btn import-btn">
                <input
                  className="state"
                  type="file"
                  accept="audio/*"
                  aria-label="Import audio file"
                  onChange={handleImport}
                />
                Import
              </label>
            </div>
            <RecCaptureBar />
          </div>
        ) : activeStep === "wav" ? (
          <div className="rec-flow-save">
            <span className="rec-flow-summary">{wavSummary ?? "One operation on the selected region"}</span>
            <button
              type="button"
              className="btn primary"
              onClick={() => dispatch({ type: "recEnterChop" })}
            >
              Chop
            </button>
            <button
              type="button"
              className="btn ghost"
              onClick={() => dispatch({ type: "recCancelChop" })}
            >
              Cancel
            </button>
          </div>
        ) : (
          <div className="rec-flow-save">
            <span className="rec-flow-summary">
              {audio?.regions.length ?? 0} regions · {selectedCount} selected {selectedCount === 1 ? "chop" : "chops"}
            </span>
            <button
              type="button"
              className="btn primary"
              aria-label="Save chops"
              disabled={selectedCount === 0}
              onClick={() => dispatch({ type: "recSaveChops" })}
            >
              Save chops
            </button>
            <button
              type="button"
              className="btn ghost"
              onClick={() => dispatch({ type: "recCancelChop" })}
            >
              Cancel
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
