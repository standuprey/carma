import { useState, type ChangeEvent, type Dispatch, type ReactNode } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import RecCaptureBar from "./RecCaptureBar";

interface RecFlowStepsProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
  toolbar?: ReactNode;
}

type FlowStep = "capture" | "chop";

export default function RecFlowSteps({ audio, dispatch, toolbar }: RecFlowStepsProps) {
  const [chosenStep, setChosenStep] = useState<FlowStep | null>(null);
  const chopping = Boolean(audio?.chopping);
  const selectedCount = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;
  const defaultStep: FlowStep = !audio || audio.recording ? "capture" : "chop";
  const activeStep = chosenStep ?? defaultStep;

  const handleImport = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    if (file) {
      setChosenStep(null);
      dispatch({ type: "recImportAudio", name: file.name });
    }
    event.currentTarget.value = "";
  };

  const captureState = activeStep === "capture" ? "active" : audio ? "done" : "locked";
  const chopState = activeStep === "chop" ? "active" : audio && !audio.recording ? "available" : "locked";

  const chooseStep = (step: FlowStep) => {
    if (step === "capture") {
      if (chopping) dispatch({ type: "recCancelChop" });
      setChosenStep("capture");
      return;
    }
    if (audio && !audio.recording) {
      if (!chopping) dispatch({ type: "recEnterChop" });
      setChosenStep("chop");
    }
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
            aria-selected={activeStep === "chop"}
            className={`rec-flow-tab ${chopState}`}
            disabled={!audio || audio.recording}
            onClick={() => chooseStep("chop")}
          >
            <span className="rec-flow-tab-step">2</span>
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
                onClick={() => {
                  setChosenStep(null);
                  dispatch({ type: "recStartOrStop" });
                }}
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
        ) : (
          <div className="rec-flow-save">
            <span className="rec-flow-summary">
              {audio?.regions.length ?? 0} regions · {selectedCount} selected {selectedCount === 1 ? "chop" : "chops"}
            </span>
            <button
              type="button"
              className="btn primary"
              aria-label="Save chops as sounds"
              disabled={selectedCount === 0}
              onClick={() => dispatch({ type: "recSaveChops" })}
            >
              Save {selectedCount} {selectedCount === 1 ? "chop" : "chops"}
            </button>
            <button
              type="button"
              className="btn ghost"
              onClick={() => {
                dispatch({ type: "recCancelChop" });
                setChosenStep("capture");
              }}
            >
              Cancel
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
