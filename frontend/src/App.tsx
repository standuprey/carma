import { useState, type CSSProperties } from "react";
import TopBar from "./shell/TopBar";
import Library from "./shell/Library";
import SignalGauge from "./shell/SignalGauge";
import SongRuler from "./shell/SongRuler";
import SongRow from "./shell/SongRow";
import PlaceholderScreen from "./shell/PlaceholderScreen";
import AddView from "./shell/AddView";
import TimelineRuler from "./design/TimelineRuler";
import BeatPanel from "./design/BeatPanel";
import PadPanel from "./design/PadPanel";
import BassPanel from "./design/BassPanel";
import { TIMELINE_LENGTHS } from "./design/timeline";
import { useBarWorkspace } from "./design/useBarWorkspace";
import { useShellState } from "./state/useShellState";
import type { Section } from "./state/fixtures";
import type { Command } from "./input/commands";
import { useKeyboardShortcuts } from "./input/useKeyboardShortcuts";
import { useMidiControl } from "./input/useMidiControl";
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
  const {
    timelineLength,
    setTimelineLength,
    rowSizes,
    setRowSize,
    cycleRowSize,
    getDraft,
    setDraft,
    clearDraft,
  } = useBarWorkspace();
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

  const placeholders = {
    rec: { title: "Rec", description: "Recording is coming soon." },
    lib: { title: "Lib", description: "Library is coming soon." },
    settings: { title: "Settings", description: "Settings are coming soon." },
  } as const;

  const runCommand = (command: Command) => {
    switch (command.type) {
      case "transport.togglePlay":
        dispatch({ type: "togglePlay" });
        return;
      case "mode.set":
        dispatch({ type: "setMode", mode: command.mode });
        return;
      case "select.prev":
      case "select.next": {
        const { section } = command;
        const items = sections.find((entry) => entry.section === section)?.items ?? [];
        if (items.length === 0) return;
        const current = items.findIndex((item) => item.id === state.selection[section]);
        const delta = command.type === "select.next" ? 1 : -1;
        const index = (current + delta + items.length) % items.length;
        dispatch({ type: "select", section, id: items[index].id });
        return;
      }
      case "timeline.nextLength": {
        const index = TIMELINE_LENGTHS.indexOf(timelineLength);
        setTimelineLength(TIMELINE_LENGTHS[(index + 1) % TIMELINE_LENGTHS.length]);
        return;
      }
      case "rows.nextSize":
        cycleRowSize(command.variant);
        return;
      case "pattern.save": {
        if (state.mode !== "bar") return;
        if (command.variant === "beat") {
          const draft = getDraft("beat", selectedBeat.id);
          if (!draft) return;
          dispatch({ type: "saveBeat", beat: { ...selectedBeat, notes: draft } });
          clearDraft("beat", selectedBeat.id);
        } else {
          const draft = getDraft("pad", selectedPad.id);
          if (!draft) return;
          dispatch({ type: "savePad", pad: { ...selectedPad, rows: draft } });
          clearDraft("pad", selectedPad.id);
        }
        return;
      }
      case "pattern.reset": {
        if (state.mode !== "bar") return;
        if (command.variant === "beat") clearDraft("beat", selectedBeat.id);
        else clearDraft("pad", selectedPad.id);
        return;
      }
    }
  };

  useMidiControl(runCommand);
  useKeyboardShortcuts(runCommand);

  const toggleCollapse = (section: Section) => {
    setCollapsed((current) => ({ ...current, [section]: !current[section] }));
  };

  const createFromAddView = () => {
    dispatch({ type: addView === "beat" ? "createBeat" : "createPad" });
    setAddView(null);
  };

  if (addView) {
    return (
      <div className="app" data-testid="app-root" data-screen={state.screen} data-mode={state.mode} data-playing={state.playing}>
        <AddView variant={addView} onBack={() => setAddView(null)} onCreate={createFromAddView} />
      </div>
    );
  }

  const activeScreen = state.screen === "bar" || state.screen === "song" ? state.screen : null;

  return (
    <div className="app" data-testid="app-root" data-screen={state.screen} data-mode={state.mode} data-playing={state.playing}>
      <TopBar
        screen={state.screen}
        playing={state.playing}
        bar={state.bar}
        onTogglePlay={() => dispatch({ type: "togglePlay" })}
        onMode={(mode) => dispatch({ type: "setMode", mode })}
        onScreen={(screen) => dispatch({ type: "openScreen", screen })}
      />

      {activeScreen === "bar" && (
        <main
          className="stage"
          style={{ "--timeline-cols": timelineLength } as CSSProperties}
        >
          <TimelineRuler length={timelineLength} onLengthChange={setTimelineLength} />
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
                {section === "beat" ? (
                  <BeatPanel
                    beat={selectedBeat}
                    draft={getDraft("beat", selectedBeat.id)}
                    timelineLength={timelineLength}
                    rowSize={rowSizes.beat}
                    onRowSize={(size) => setRowSize("beat", size)}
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
                    rowSize={rowSizes.pad}
                    onRowSize={(size) => setRowSize("pad", size)}
                    onDraftChange={(rows) => setDraft("pad", selectedPad.id, rows)}
                    onDraftClear={() => clearDraft("pad", selectedPad.id)}
                    onSave={(pad) => dispatch({ type: "savePad", pad })}
                    onSaveAsNew={(name, rows) => dispatch({ type: "addNamedPad", name, rows })}
                  />
                ) : (
                  <BassPanel take={selectedBass} timelineLength={timelineLength} />
                )}
              </div>
            </section>
          ))}
        </main>
      )}

      {activeScreen === "song" && (
        <main className="song-screen">
          <SongRuler queued={queued} />
          {sections.map(({ section, title, items }) => (
            <SongRow
              key={section}
              section={section}
              title={title}
              items={items}
              slotIds={state.fixtures.song[section]}
              fixtures={state.fixtures}
              selectedId={state.selection[section]}
              playing={state.playing}
              bar={state.bar}
              onSelect={(id) => dispatch({ type: "select", section, id })}
            />
          ))}
        </main>
      )}

      {state.screen === "rec" && <PlaceholderScreen {...placeholders.rec} />}
      {state.screen === "lib" && <PlaceholderScreen {...placeholders.lib} />}
      {state.screen === "settings" && <PlaceholderScreen {...placeholders.settings} />}
    </div>
  );
}
