import { useState, type CSSProperties } from "react";
import TopBar from "./shell/TopBar";
import Library from "./shell/Library";
import SignalGauge from "./shell/SignalGauge";
import SongRuler from "./shell/SongRuler";
import SongLane from "./shell/SongLane";
import Mixer from "./shell/Mixer";
import AddView from "./shell/AddView";
import TimelineRuler from "./design/TimelineRuler";
import BeatPanel from "./design/BeatPanel";
import PadPanel from "./design/PadPanel";
import BassPanel from "./design/BassPanel";
import { useBarWorkspace } from "./design/useBarWorkspace";
import { useShellState } from "./state/useShellState";
import type { Section } from "./state/fixtures";
import "./shell/shell.css";
import "./design/bar.css";

type AddVariant = "beat" | "pad" | null;

function narrowDefaults(): Record<Section, boolean> {
  const narrow =
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(max-width: 1080px)").matches;
  return { beat: narrow, pad: narrow, bass: narrow };
}

export default function App() {
  const { state, dispatch } = useShellState();
  const { timelineLength, setTimelineLength, getDraft, setDraft, clearDraft } = useBarWorkspace();
  const [collapsed, setCollapsed] = useState<Record<Section, boolean>>(narrowDefaults);
  const [addView, setAddView] = useState<AddVariant>(null);

  const queued = Boolean(state.queued.beat || state.queued.pad || state.queued.bass);
  const selectedBeat = state.fixtures.beats.find((beat) => beat.id === state.selection.beat) ?? state.fixtures.beats[0];
  const selectedPad = state.fixtures.pads.find((pad) => pad.id === state.selection.pad) ?? state.fixtures.pads[0];
  const selectedBass = state.fixtures.bassTakes.find((take) => take.id === state.selection.bass) ?? state.fixtures.bassTakes[0];

  const sections: { section: Section; title: string; items: { id: string; label: string; name: string }[] }[] = [
    { section: "beat", title: "Beat", items: state.fixtures.beats },
    { section: "pad", title: "Pad", items: state.fixtures.pads },
    { section: "bass", title: "Bass", items: state.fixtures.bassTakes },
  ];

  const toggleCollapse = (section: Section) => {
    setCollapsed((current) => ({ ...current, [section]: !current[section] }));
  };

  const createFromAddView = () => {
    dispatch({ type: addView === "beat" ? "createBeat" : "createPad" });
    setAddView(null);
  };

  if (addView) {
    return (
      <div className="app" data-testid="app-root" data-mode={state.mode} data-playing={state.playing}>
        <AddView variant={addView} onBack={() => setAddView(null)} onCreate={createFromAddView} />
      </div>
    );
  }

  return (
    <div className="app" data-testid="app-root" data-mode={state.mode} data-playing={state.playing}>
      <TopBar
        mode={state.mode}
        playing={state.playing}
        bar={state.bar}
        onTogglePlay={() => dispatch({ type: "togglePlay" })}
        onMode={(mode) => dispatch({ type: "setMode", mode })}
      />

      <main
        className="stage"
        style={state.mode === "bar" ? ({ "--timeline-cols": timelineLength } as CSSProperties) : undefined}
      >
        {state.mode === "song" && <SongRuler queued={queued} />}
        {state.mode === "bar" && <TimelineRuler length={timelineLength} onLengthChange={setTimelineLength} />}
        {sections.map(({ section, title, items }) => (
          <section className={`lane-row ${section}`} key={section}>
            <Library
              section={section}
              title={title}
              items={items}
              selectedId={state.selection[section]}
              collapsed={collapsed[section]}
              onToggleCollapse={() => toggleCollapse(section)}
              onSelect={(id) => dispatch({ type: "select", section, id })}
              onAdd={section === "bass" ? undefined : () => setAddView(section as "beat" | "pad")}
              onFile={section === "bass" ? (name) => dispatch({ type: "addBass", name }) : undefined}
            />
            <SignalGauge />
            <div className="lane-main">
              {state.mode === "bar" ? (
                section === "beat" ? (
                  <BeatPanel
                    beat={selectedBeat}
                    draft={getDraft("beat", selectedBeat.id)}
                    timelineLength={timelineLength}
                    onDraftChange={(notes) => setDraft("beat", selectedBeat.id, notes)}
                    onDraftClear={() => clearDraft("beat", selectedBeat.id)}
                    onSave={(beat) => dispatch({ type: "saveBeat", beat })}
                    onSaveAsNew={(name, notes) => dispatch({ type: "addNamedBeat", name, notes })}
                  />
                ) : section === "pad" ? (
                  <PadPanel
                    pad={selectedPad}
                    draft={getDraft("pad", selectedPad.id)}
                    timelineLength={timelineLength}
                    onDraftChange={(rows) => setDraft("pad", selectedPad.id, rows)}
                    onDraftClear={() => clearDraft("pad", selectedPad.id)}
                    onSave={(pad) => dispatch({ type: "savePad", pad })}
                    onSaveAsNew={(name, rows) => dispatch({ type: "addNamedPad", name, rows })}
                  />
                ) : (
                  <BassPanel take={selectedBass} timelineLength={timelineLength} />
                )
              ) : (
                <SongLane
                  section={section}
                  title={title}
                  slotIds={state.fixtures.song[section]}
                  fixtures={state.fixtures}
                  playing={state.playing}
                  bar={state.bar}
                />
              )}
            </div>
          </section>
        ))}
      </main>

      <Mixer />
    </div>
  );
}
