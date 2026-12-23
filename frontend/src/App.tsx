import { useState } from "react";
import TopBar from "./shell/TopBar";
import Library from "./shell/Library";
import SignalGauge from "./shell/SignalGauge";
import BeatEditor from "./shell/BeatEditor";
import PadEditor from "./shell/PadEditor";
import BassEditor from "./shell/BassEditor";
import ChainRuler from "./shell/ChainRuler";
import ChainLane from "./shell/ChainLane";
import Mixer from "./shell/Mixer";
import AddView from "./shell/AddView";
import { useShellState } from "./state/useShellState";
import type { Section } from "./state/fixtures";
import "./shell/shell.css";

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

      <main className="stage">
        {state.mode === "chain" && <ChainRuler queued={queued} />}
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
              {state.mode === "design" ? (
                section === "beat" ? (
                  <BeatEditor beat={selectedBeat} playing={state.playing} step={state.step} />
                ) : section === "pad" ? (
                  <PadEditor pad={selectedPad} />
                ) : (
                  <BassEditor take={selectedBass} />
                )
              ) : (
                <ChainLane
                  section={section}
                  title={title}
                  slotIds={state.fixtures.chain[section]}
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
