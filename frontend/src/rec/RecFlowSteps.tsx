import { useState, type ChangeEvent, type Dispatch, type ReactNode } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import RecCaptureBar from "./RecCaptureBar";

interface RecFlowStepsProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
  toolbar?: ReactNode;
}

type FlowStep = "capture" | "chop" | "save";

export default function RecFlowSteps({ audio, dispatch, toolbar }: RecFlowStepsProps) {
  const [chosenStep, setChosenStep] = useState<FlowStep | null>(null);
  const chopping = Boolean(audio?.chopping);
  const selectedCount = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;
  const defaultStep: FlowStep = chopping ? "save" : audio && !audio.recording ? "chop" : "capture";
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
  const chopState =
    activeStep === "chop" ? "active" : chopping ? "done" : audio && !audio.recording ? "available" : "locked";
  const saveState = activeStep === "save" ? "active" : chopping ? "available" : "locked";

  const chooseStep = (step: FlowStep) => {
    if (step === "capture" && !chopping) setChosenStep("capture");
    else if (step === "chop" && audio && !audio.recording && !chopping) setChosenStep("chop");
    else if (step === "save" && chopping) setChosenStep("save");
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
          disabled={chopping}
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
          disabled={!audio || audio.recording || chopping}
          onClick={() => chooseStep("chop")}
        >
          <span className="rec-flow-tab-step">2</span>
          <span>Chop</span>
        </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeStep === "save"}
            className={`rec-flow-tab ${saveState}`}
            disabled={!chopping}
            onClick={() => chooseStep("save")}
          >
            <span className="rec-flow-tab-step">3</span>
            <span>Save sounds</span>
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
        ) : activeStep === "chop" ? (
          <div className="rec-flow-chop">
            <span className="rec-flow-summary">
              {audio ? `${audio.name} · ${audio.duration} · choose Chop to mark regions` : ""}
            </span>
            <button
              type="button"
              className="tool-btn chop"
              onClick={() => {
                setChosenStep(null);
                dispatch({ type: "recEnterChop" });
              }}
            >
              Chop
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
                setChosenStep(null);
                dispatch({ type: "recCancelChop" });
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
