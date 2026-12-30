import type { Dispatch } from "react";
import { ChevronLeft } from "lucide-react";
import type { ShellAction, ShellState } from "../state/shellState";
import { useKeymap } from "../input/keymap";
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

  useKeymap([
    { keys: ["h"], run: () => dispatch({ type: "openScreen", screen: "lib" }) },
    {
      keys: ["e"],
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="Audio name"]:not(:disabled)')?.focus(),
    },
    { keys: ["y"], run: () => { if (audio && !chopping) dispatch({ type: "recDuplicate" }); } },
    {
      keys: ["s"],
      run: () => {
        if (chopping) {
          const selected = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;
          if (selected > 0) dispatch({ type: "recSaveChops" });
        } else if (audio) {
          dispatch({ type: "recSave" });
        }
      },
    },
    { keys: ["c"], run: () => { if (audio && !chopping) dispatch({ type: "recEnterChop" }); } },
    { keys: ["r"], run: () => dispatch({ type: "recStartOrStop" }) },
    {
      keys: ["i"],
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="Import audio file"]')?.click(),
    },
    {
      keys: ["a"],
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="AI prompt"]')?.focus(),
    },
    { keys: ["p"], run: () => { if (audio && !chopping) dispatch({ type: "recAddPluginSlot" }); } },
    { keys: ["n"], run: () => { if (chopping) dispatch({ type: "recAddRegion" }); } },
    {
      keys: ["x"],
      run: () => {
        if (!chopping) return;
        const active = document.activeElement;
        const item = active instanceof HTMLElement ? active.closest<HTMLElement>(".chop-item") : null;
        const id = item?.dataset.regionId;
        if (id) dispatch({ type: "recRemoveRegion", id });
      },
    },
    ...(chopping ? [{ keys: ["escape"], run: () => dispatch({ type: "recCancelChop" }) }] : []),
  ]);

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
          {audio?.recording && (
            <span className="recording-pill">
              <i aria-hidden="true" />
              Recording · {audio.duration}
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
