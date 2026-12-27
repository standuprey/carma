import TopBar from "./shell/TopBar";
import SongRuler from "./shell/SongRuler";
import SongRow from "./shell/SongRow";
import PlaceholderScreen from "./shell/PlaceholderScreen";
import LibraryScreen from "./library/LibraryScreen";
import SoundbankPlaceholder from "./library/SoundbankPlaceholder";
import BarWorkspace from "./design/BarWorkspace";
import { TIMELINE_LENGTHS } from "./design/timeline";
import { useBarWorkspace } from "./design/useBarWorkspace";
import { useShellState } from "./state/useShellState";
import type { Section } from "./state/fixtures";
import type { Command } from "./input/commands";
import { useKeyboardShortcuts } from "./input/useKeyboardShortcuts";
import { useMidiControl } from "./input/useMidiControl";
import "./shell/shell.css";
import "./design/bar.css";

export default function App() {
  const { state, dispatch } = useShellState();
  const { timelineLength, setTimelineLength, cycleRowSize } = useBarWorkspace();

  const queued = Boolean(state.queued.beat || state.queued.pad || state.queued.bass);
  const selectedBass = state.fixtures.bassTakes.find((take) => take.id === state.selection.bass) ?? state.fixtures.bassTakes[0];
  const selectedLibraryAudio = state.librarySelection.audioId
    ? state.library.audios.audios.find((audio) => audio.id === state.librarySelection.audioId) ?? null
    : null;

  const sections: { section: Section; title: string; items: { id: string; label: string; name: string }[] }[] = [
    { section: "beat", title: "Beat", items: state.fixtures.beats },
    { section: "pad", title: "Pad", items: state.fixtures.pads },
    { section: "bass", title: "Bass", items: state.fixtures.bassTakes },
  ];

  const placeholders = {
    rec: {
      title: "Rec",
      description: selectedLibraryAudio
        ? `Selected audio: ${selectedLibraryAudio.name} · ${selectedLibraryAudio.media}`
        : `Recording is coming soon. Selected take: ${selectedBass?.name ?? ""}`,
    },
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
  useKeyboardShortcuts(runCommand);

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
      />

      {activeScreen === "bar" && (
        <BarWorkspace state={state} dispatch={dispatch} timelineLength={timelineLength} />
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
      {state.screen === "lib" && <LibraryScreen state={state} dispatch={dispatch} />}
      {state.screen === "soundbank" && (
        <SoundbankPlaceholder
          library={state.library}
          selection={state.librarySelection}
          onBack={() => dispatch({ type: "openScreen", screen: "lib" })}
        />
      )}
      {state.screen === "settings" && <PlaceholderScreen {...placeholders.settings} />}
    </div>
  );
}
