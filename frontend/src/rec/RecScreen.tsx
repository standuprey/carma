import type { Dispatch } from "react";
import { ChevronLeft } from "lucide-react";
import type { ShellAction, ShellState } from "../state/shellState";
import { useKeymap } from "../input/keymap";
import RecToolbar from "./RecToolbar";
import RecFlowSteps from "./RecFlowSteps";
import RecWaveform from "./RecWaveform";
import RecChopPanel from "./RecChopPanel";
import RecPluginRack from "./RecPluginRack";
import WavOperationsPanel from "./WavOperationsPanel";
import { useWavEditor } from "./useWavEditor";

interface RecScreenProps {
  state: ShellState;
  dispatch: Dispatch<ShellAction>;
}

export default function RecScreen({ state, dispatch }: RecScreenProps) {
  const audio = state.rec.audio;
  const chopping = Boolean(audio?.chopping);
  const activeStep = audio && !audio.recording && state.rec.wavOpen ? "wav" : chopping ? "chop" : "capture";
  const wavEditor = useWavEditor({
    media: audio?.media ?? "",
    waveform: audio?.waveform ?? "",
    durationSeconds: audio?.durationSeconds ?? 0,
    enabled: activeStep === "wav" && Boolean(audio && !audio.recording),
    keymap: activeStep === "wav" && Boolean(audio && !audio.recording),
    resetKey: `${audio?.libraryId ?? audio?.name ?? "none"}:${activeStep === "wav" ? "wav" : "off"}`,
    onApplied: (result) =>
      dispatch({
        type: "recApplyWav",
        waveform: result.waveform,
        duration: result.duration,
        durationSeconds: result.durationSeconds,
      }),
  });
  const activeRegion = () => {
    if (!audio) return null;
    const active = document.activeElement;
    const item = active instanceof HTMLElement ? active.closest<HTMLElement>(".chop-item") : null;
    const id = item?.dataset.regionId;
    return audio.regions.find((region) => region.id === id) ?? audio.regions[0] ?? null;
  };
  const focusChop = (delta: number) => {
    const inputs = Array.from(document.querySelectorAll<HTMLInputElement>(".chop-item .chop-check input"));
    if (inputs.length === 0) return;
    const activeItem = document.activeElement instanceof HTMLElement
      ? document.activeElement.closest(".chop-item")
      : null;
    const current = inputs.findIndex((input) => input.closest(".chop-item") === activeItem);
    const next = current < 0 ? (delta > 0 ? 0 : inputs.length - 1) : (current + delta + inputs.length) % inputs.length;
    inputs[next]?.focus();
  };
  const moveBorder = (edge: "start" | "end", delta: number) => {
    if (!chopping) return;
    const region = activeRegion();
    if (!region) return;
    const value = Math.round((region[edge] + delta) * 100) / 100;
    dispatch({ type: "recUpdateRegion", id: region.id, patch: { [edge]: value } });
  };

  useKeymap([
    { keys: ["h"], label: "Back to Lib", run: () => dispatch({ type: "openScreen", screen: "lib" }) },
    {
      keys: ["e"],
      label: "Focus audio name",
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="Audio name"]:not(:disabled)')?.focus(),
    },
    { keys: ["y"], label: "Duplicate audio", run: () => { if (audio && !chopping) dispatch({ type: "recDuplicate" }); } },
    {
      keys: ["s"],
      label: chopping ? "Save chops" : "Save audio",
      run: () => {
        if (chopping) {
          const selected = audio?.regions.filter((region) => region.selected && region.end > region.start).length ?? 0;
          if (selected > 0) dispatch({ type: "recSaveChops" });
        } else if (audio) {
          dispatch({ type: "recSave" });
        }
      },
    },
    { keys: ["c"], label: "Enter chop mode", run: () => { if (audio && !chopping) dispatch({ type: "recEnterChop" }); } },
    { keys: ["r"], label: audio?.recording ? "Stop recording" : "Start recording", run: () => dispatch({ type: "recStartOrStop" }) },
    {
      keys: ["i"],
      label: "Import audio file",
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="Import audio file"]')?.click(),
    },
    {
      keys: ["a"],
      label: "Focus AI prompt",
      run: () => document.querySelector<HTMLInputElement>('.rec-screen input[aria-label="AI prompt"]')?.focus(),
    },
    { keys: ["p"], label: "Add plugin slot", run: () => { if (audio && !chopping) dispatch({ type: "recAddPluginSlot" }); } },
    { keys: ["n"], label: "Add chop region", run: () => { if (chopping) dispatch({ type: "recAddRegion" }); } },
    {
      keys: ["x"],
      label: "Remove active chop",
      run: () => {
        if (!chopping) return;
        const region = activeRegion();
        if (region) dispatch({ type: "recRemoveRegion", id: region.id });
      },
    },
    ...(chopping
      ? [
          { keys: ["j"], label: "Select next chop", run: () => focusChop(1) },
          { keys: ["k"], label: "Select previous chop", run: () => focusChop(-1) },
          { keys: ["["], label: "Move chop start left 0.1s", run: () => moveBorder("start", -0.1) },
          { keys: ["]"], label: "Move chop start right 0.1s", run: () => moveBorder("start", 0.1) },
          { keys: ["shift+["], label: "Move chop start left 1s", run: () => moveBorder("start", -1) },
          { keys: ["shift+]"], label: "Move chop start right 1s", run: () => moveBorder("start", 1) },
          { keys: ["ctrl+["], label: "Move chop start left 0.01s", run: () => moveBorder("start", -0.01) },
          { keys: ["ctrl+]"], label: "Move chop start right 0.01s", run: () => moveBorder("start", 0.01) },
          { keys: [","], label: "Move chop end left 0.1s", run: () => moveBorder("end", -0.1) },
          { keys: ["."], label: "Move chop end right 0.1s", run: () => moveBorder("end", 0.1) },
          { keys: ["escape"], label: "Cancel chop mode", run: () => dispatch({ type: "recCancelChop" }) },
        ]
      : []),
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
          <RecFlowSteps
            audio={audio}
            dispatch={dispatch}
            toolbar={<RecToolbar audio={audio} dispatch={dispatch} />}
            step={activeStep}
            wavSummary={wavEditor.summary}
          />
          {audio && activeStep === "wav" ? (
            <>
              <RecWaveform
                audio={audio}
                selection={wavEditor.selection}
                onSelectionChange={wavEditor.setSelection}
              />
              <WavOperationsPanel editor={wavEditor} />
            </>
          ) : audio && chopping ? (
            <>
              <RecWaveform
                audio={audio}
                onUpdateRegion={(id, patch) => dispatch({ type: "recUpdateRegion", id, patch })}
                onAddRegionAt={(seconds) => dispatch({ type: "recAddRegion", at: seconds })}
              />
              <RecChopPanel audio={audio} dispatch={dispatch} />
            </>
          ) : (
            <>
              <RecWaveform audio={audio} />
            </>
          )}
        </section>
        <RecPluginRack
          audio={audio}
          draft={audio?.draftId ? state.pluginDrafts[audio.draftId] ?? null : null}
          pluginNames={state.pluginNames}
          dispatch={dispatch}
        />
      </div>
    </main>
  );
}
