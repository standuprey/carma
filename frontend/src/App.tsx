import TopBar from "./shell/TopBar";
import SongRuler from "./shell/SongRuler";
import SongRow from "./shell/SongRow";
import PlaceholderScreen from "./shell/PlaceholderScreen";
import LibraryScreen from "./library/LibraryScreen";
import SoundbankScreen from "./soundbank/SoundbankScreen";
import RecScreen from "./rec/RecScreen";
import BarWorkspace from "./design/BarWorkspace";
import { TIMELINE_LENGTHS } from "./design/timeline";
import { useBarWorkspace } from "./design/useBarWorkspace";
import { useShellState } from "./state/useShellState";
import { songTimelineBars, type Screen, type Section } from "./state/fixtures";
import type { Command } from "./input/commands";
import { useMidiControl } from "./input/useMidiControl";
import { KeymapProvider, useKeymap } from "./input/keymap";
import "./shell/shell.css";
import "./design/bar.css";
import "./rec/rec.css";

function CarmaApp() {
  const { state, dispatch } = useShellState();
  const workspace = useBarWorkspace();
  const { timelineLength, setTimelineLength, cycleRowSize } = workspace;

  const queued = Boolean(state.queued.beat || state.queued.pad || state.queued.bass);
  const songBars = songTimelineBars(state.fixtures);

  const sections: { section: Section; title: string; items: { id: string; label: string; name: string }[] }[] = [
    { section: "beat", title: "Beat", items: state.fixtures.beats },
    { section: "pad", title: "Pad", items: state.fixtures.pads },
    { section: "bass", title: "Bass", items: state.fixtures.bassTakes },
  ];

  const placeholders = {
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
      case "pattern.save":
      case "pattern.reset":
        return;
    }
  };

  useMidiControl(runCommand);
  const navigate = (screen: Screen) => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    dispatch({ type: "openScreen", screen });
  };
  useKeymap([
    { keys: ["space"], label: "Play or stop", run: () => dispatch({ type: "togglePlay" }) },
    { keys: ["n", "b"], label: "Open Bar", run: () => navigate("bar") },
    { keys: ["n", "s"], label: "Open Song", run: () => navigate("song") },
    { keys: ["n", "l"], label: "Open Lib", run: () => navigate("lib") },
    { keys: ["n", "d"], label: "Open Sound", run: () => navigate("sound") },
    { keys: ["n", "k"], label: "Open Soundbank", run: () => navigate("soundbank") },
    { keys: ["n", "r"], label: "Open Rec", run: () => navigate("rec") },
    { keys: ["n", "g"], label: "Open Settings", run: () => navigate("settings") },
    { keys: ["u"], label: "Undo last Rec edit", run: () => { if (state.screen === "rec") dispatch({ type: "recUndo" }); } },
  ]);

  const activeScreen = state.screen === "bar" || state.screen === "song" ? state.screen : null;

  return (
    <div className="app" data-testid="app-root" data-screen={state.screen} data-mode={state.mode} data-playing={state.playing}>
      <TopBar
        screen={state.screen}
        playing={state.playing}
        bar={state.bar}
        bars={Math.ceil(timelineLength / 4)}
        divisions={timelineLength}
        onTogglePlay={() => dispatch({ type: "togglePlay" })}
        onMode={(mode) => dispatch({ type: "setMode", mode })}
        onScreen={(screen) => dispatch({ type: "openScreen", screen })}
        onUndo={() => {
          if (state.screen === "rec") dispatch({ type: "recUndo" });
        }}
      />

      {activeScreen === "bar" && (
        <BarWorkspace state={state} dispatch={dispatch} workspace={workspace} />
      )}

      {activeScreen === "song" && (
        <main className="song-screen">
          <div className="song-scroll">
            <div className="song-board">
              <SongRuler queued={queued} bars={songBars} />
              {sections.map(({ section, title, items }) => (
                <SongRow
                  key={section}
                  section={section}
                  title={title}
                  items={items}
                  clips={state.fixtures.song[section]}
                  bars={songBars}
                  fixtures={state.fixtures}
                  selectedId={state.selection[section]}
                  playing={state.playing}
                  bar={state.bar}
                  onAddClip={(itemId, repeat) => dispatch({ type: "addSongClip", section, itemId, repeat })}
                />
              ))}
            </div>
          </div>
        </main>
      )}

      {state.screen === "rec" && <RecScreen state={state} dispatch={dispatch} />}
      {state.screen === "lib" && <LibraryScreen state={state} dispatch={dispatch} />}
      {(state.screen === "sound" || state.screen === "soundbank") && (
        <SoundbankScreen state={state} dispatch={dispatch} />
      )}
      {state.screen === "settings" && <PlaceholderScreen {...placeholders.settings} />}
    </div>
  );
}

export default function App() {
  return (
    <KeymapProvider>
      <CarmaApp />
    </KeymapProvider>
  );
}
