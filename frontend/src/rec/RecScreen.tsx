import type { Dispatch } from "react";
import { ChevronLeft } from "lucide-react";
import type { ShellAction, ShellState } from "../state/shellState";
import RecToolbar from "./RecToolbar";
import RecCaptureBar from "./RecCaptureBar";
import RecWaveform from "./RecWaveform";
import RecChopPanel from "./RecChopPanel";
import RecEditStrip from "./RecEditStrip";
import RecPluginRack from "./RecPluginRack";

interface RecScreenProps {
  state: ShellState;
  dispatch: Dispatch<ShellAction>;
}

export default function RecScreen({ state, dispatch }: RecScreenProps) {
  const audio = state.rec.audio;
  const chopping = Boolean(audio?.chopping);

  return (
    <main className="rec-screen" aria-label="Rec screen">
      <div className="rec-shell">
        <div className="rec-header">
          <button
            type="button"
            className="rec-back-link"
            aria-label="Back to Lib"
            title="Back to Lib"
            onClick={() => dispatch({ type: "openScreen", screen: "lib" })}
          >
            <ChevronLeft size={13} aria-hidden="true" />
          </button>
          <h1 className="rec-screen-title">Rec</h1>
          {audio ? (
            audio.recording ? (
              <span className="recording-pill">
                <i aria-hidden="true" />
                Recording · {audio.duration}
              </span>
            ) : (
              <span className="state-pill">{audio.libraryId ? "Audio selected" : "In-memory audio"}</span>
            )
          ) : (
            <span className="state-pill empty">No audio selected</span>
          )}
          {audio && state.rec.saved && !audio.recording && (
            <span className="saved-pill">
              <i aria-hidden="true" />
              Saved
            </span>
          )}
        </div>

        <section className="panel rec-panel">
          <RecToolbar audio={audio} chopping={chopping} dispatch={dispatch} />
          <RecCaptureBar audio={audio} dispatch={dispatch} />
          {audio && chopping ? (
            <>
              <div className="chop-hint">
                <strong>Chop mode</strong>
                <span>
                  Auto-selected regions best effort. Drag boundaries, add or remove regions, then save selected
                  chops as sounds.
                </span>
              </div>
              <RecWaveform audio={audio} />
              <RecChopPanel audio={audio} dispatch={dispatch} />
            </>
          ) : (
            <>
              <RecWaveform audio={audio} />
              <RecEditStrip audio={audio} dispatch={dispatch} />
              <RecPluginRack audio={audio} dispatch={dispatch} />
            </>
          )}
        </section>
      </div>
    </main>
  );
}
