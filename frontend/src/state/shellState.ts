import {
  SONG_BARS,
  STEPS_PER_BAR,
  cloneRows,
  createInitialFixtures,
  nextItemLabel,
  type BeatPattern,
  type Fixtures,
  type Mode,
  type PadPattern,
  type Screen,
  type Section,
  type TimelineRow,
} from "./fixtures";
import {
  createInitialLibrary,
  deleteLibraryAudio,
  deleteLibrarySound,
  deleteLibrarySoundbank,
  importLibraryAudio,
  importLibrarySound,
  resolveSoundbankTarget,
  type LibrarySelection,
  type LibraryState,
  type LibraryTarget,
} from "./library";

export { STEPS_PER_BAR, TICK_MS } from "./fixtures";

export interface QueueState {
  beat: string | null;
  pad: string | null;
  bass: string | null;
}

export interface ShellState {
  fixtures: Fixtures;
  library: LibraryState;
  librarySelection: LibrarySelection;
  selection: Record<Section, string>;
  screen: Screen;
  lastMode: Mode;
  mode: Mode;
  playing: boolean;
  playOrigin: Mode | null;
  bar: number;
  step: number;
  queued: QueueState;
}

export type ShellAction =
  | { type: "select"; section: Section; id: string }
  | { type: "setMode"; mode: Mode }
  | { type: "openScreen"; screen: Screen }
  | { type: "openLibrarySoundbank"; target: LibraryTarget }
  | { type: "openLibraryAudio"; id: string }
  | { type: "importLibraryAudio"; name: string }
  | { type: "importLibrarySound"; name: string }
  | { type: "deleteLibraryAudio"; id: string }
  | { type: "deleteLibrarySound"; id: string }
  | { type: "deleteLibrarySoundbank"; id: string }
  | { type: "togglePlay" }
  | { type: "tick" }
  | { type: "createBeat" }
  | { type: "createPad" }
  | { type: "saveBeat"; beat: BeatPattern }
  | { type: "savePad"; pad: PadPattern }
  | { type: "addNamedBeat"; name: string; notes: TimelineRow[] }
  | { type: "addNamedPad"; name: string; rows: TimelineRow[] }
  | { type: "addBass"; name: string }
  | { type: "renameBeat"; id: string; name: string }
  | { type: "renamePad"; id: string; name: string }
  | { type: "renameBass"; id: string; name: string }
  | { type: "deleteBeat"; id: string }
  | { type: "deletePad"; id: string }
  | { type: "deleteBass"; id: string }
  | { type: "reset" };

function emptyQueue(): QueueState {
  return { beat: null, pad: null, bass: null };
}

export function createInitialState(): ShellState {
  return {
    fixtures: createInitialFixtures(),
    library: createInitialLibrary(),
    librarySelection: { soundId: null, soundbankId: null, audioId: null },
    selection: { beat: "beat-a", pad: "pad-a", bass: "bass-1" },
    screen: "bar",
    lastMode: "bar",
    mode: "bar",
    playing: false,
    playOrigin: null,
    bar: 0,
    step: 0,
    queued: emptyQueue(),
  };
}

function stopPlayback(state: ShellState): ShellState {
  return { ...state, playing: false, playOrigin: null, bar: 0, step: 0, queued: emptyQueue() };
}

function selectItem(state: ShellState, section: Section, id: string): ShellState {
  const selection = { ...state.selection, [section]: id };
  const shouldQueue = state.screen === "song" && state.playing && state.playOrigin === "song";
  return {
    ...state,
    selection,
    queued: shouldQueue ? { ...state.queued, [section]: id } : state.queued,
  };
}

function createNamedBeat(state: ShellState, name: string, notes: TimelineRow[]): ShellState {
  const label = nextItemLabel(state.fixtures.beats);
  const beat: BeatPattern = {
    id: `beat-${label.toLowerCase()}`,
    label,
    name,
    notes: cloneRows(notes),
  };
  return {
    ...state,
    fixtures: { ...state.fixtures, beats: [...state.fixtures.beats, beat] },
    selection: { ...state.selection, beat: beat.id },
    mode: "bar",
  };
}

function createNamedPad(state: ShellState, name: string, rows: TimelineRow[]): ShellState {
  const label = nextItemLabel(state.fixtures.pads);
  const pad: PadPattern = {
    id: `pad-${label.toLowerCase()}`,
    label,
    name,
    rows: cloneRows(rows),
  };
  return {
    ...state,
    fixtures: { ...state.fixtures, pads: [...state.fixtures.pads, pad] },
    selection: { ...state.selection, pad: pad.id },
    mode: "bar",
  };
}

function createBeat(state: ShellState): ShellState {
  const current = state.fixtures.beats.find((beat) => beat.id === state.selection.beat) ?? state.fixtures.beats[0];
  return createNamedBeat(state, `Beat ${nextItemLabel(state.fixtures.beats)}`, current.notes);
}

function createPad(state: ShellState): ShellState {
  const current = state.fixtures.pads.find((pad) => pad.id === state.selection.pad) ?? state.fixtures.pads[0];
  return createNamedPad(state, `Pad ${nextItemLabel(state.fixtures.pads)}`, current.rows);
}

function saveBeat(state: ShellState, beat: BeatPattern): ShellState {
  const saved = { ...beat, notes: cloneRows(beat.notes) };
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      beats: state.fixtures.beats.map((item) => (item.id === saved.id ? saved : item)),
    },
  };
}

function savePad(state: ShellState, pad: PadPattern): ShellState {
  const saved = { ...pad, rows: cloneRows(pad.rows) };
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      pads: state.fixtures.pads.map((item) => (item.id === saved.id ? saved : item)),
    },
  };
}

function addBass(state: ShellState, name: string): ShellState {
  const count = state.fixtures.bassTakes.length + 1;
  const label = nextItemLabel(state.fixtures.bassTakes);
  const take = { id: `bass-${count}`, label, name, waveform: state.fixtures.bassTakes[0].waveform };
  const withTake = {
    ...state,
    fixtures: { ...state.fixtures, bassTakes: [...state.fixtures.bassTakes, take] },
  };
  return selectItem(withTake, "bass", take.id);
}

function renameBeat(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      beats: state.fixtures.beats.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function renamePad(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      pads: state.fixtures.pads.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function renameBass(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      bassTakes: state.fixtures.bassTakes.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function deleteBeat(state: ShellState, id: string): ShellState {
  if (state.fixtures.beats.length <= 1) return state;
  const beats = state.fixtures.beats.filter((item) => item.id !== id);
  return {
    ...state,
    fixtures: { ...state.fixtures, beats },
    selection: { ...state.selection, beat: state.selection.beat === id ? beats[0].id : state.selection.beat },
  };
}

function deletePad(state: ShellState, id: string): ShellState {
  if (state.fixtures.pads.length <= 1) return state;
  const pads = state.fixtures.pads.filter((item) => item.id !== id);
  return {
    ...state,
    fixtures: { ...state.fixtures, pads },
    selection: { ...state.selection, pad: state.selection.pad === id ? pads[0].id : state.selection.pad },
  };
}

function deleteBass(state: ShellState, id: string): ShellState {
  if (state.fixtures.bassTakes.length <= 1) return state;
  const bassTakes = state.fixtures.bassTakes.filter((item) => item.id !== id);
  return {
    ...state,
    fixtures: { ...state.fixtures, bassTakes },
    selection: { ...state.selection, bass: state.selection.bass === id ? bassTakes[0].id : state.selection.bass },
  };
}

function tick(state: ShellState): ShellState {
  if (!state.playing) return state;
  let step = state.step + 1;
  let bar = state.bar;
  let fixtures = state.fixtures;
  let queued = state.queued;
  if (step >= STEPS_PER_BAR) {
    step = 0;
    bar = (bar + 1) % SONG_BARS;
    if (queued.beat || queued.pad || queued.bass) {
      const song = { ...fixtures.song };
      (["beat", "pad", "bass"] as Section[]).forEach((section) => {
        const id = queued[section];
        if (id) {
          song[section] = [...song[section]];
          song[section][bar] = id;
        }
      });
      fixtures = { ...fixtures, song };
      queued = emptyQueue();
    }
  }
  return { ...state, step, bar, fixtures, queued };
}

export function reducer(state: ShellState, action: ShellAction): ShellState {
  switch (action.type) {
    case "select":
      return selectItem(state, action.section, action.id);
    case "setMode": {
      if (state.mode === action.mode && state.screen === action.mode) return state;
      const next = { ...state, mode: action.mode, lastMode: action.mode, screen: action.mode };
      if (state.playing && action.mode === "song" && state.playOrigin === "bar") {
        return stopPlayback(next);
      }
      return next;
    }
    case "openScreen": {
      if (state.screen === action.screen) return state;
      if (action.screen === "bar" || action.screen === "song") {
        return reducer(state, { type: "setMode", mode: action.screen });
      }
      const librarySelection =
        action.screen === "rec" ? { ...state.librarySelection, audioId: null } : state.librarySelection;
      return { ...stopPlayback(state), screen: action.screen, librarySelection };
    }
    case "openLibrarySoundbank": {
      const target = resolveSoundbankTarget(state.library, action.target);
      return {
        ...stopPlayback(state),
        screen: "soundbank",
        librarySelection: { ...target, audioId: null },
      };
    }
    case "openLibraryAudio":
      return {
        ...stopPlayback(state),
        screen: "rec",
        librarySelection: { ...state.librarySelection, audioId: action.id },
      };
    case "importLibraryAudio":
      return { ...state, library: importLibraryAudio(state.library, action.name).library };
    case "importLibrarySound":
      return { ...state, library: importLibrarySound(state.library, action.name).library };
    case "deleteLibraryAudio": {
      const library = deleteLibraryAudio(state.library, action.id);
      const librarySelection =
        state.librarySelection.audioId === action.id
          ? { ...state.librarySelection, audioId: null }
          : state.librarySelection;
      return { ...state, library, librarySelection };
    }
    case "deleteLibrarySound": {
      const library = deleteLibrarySound(state.library, action.id);
      const librarySelection =
        state.librarySelection.soundId === action.id
          ? { ...state.librarySelection, soundId: null }
          : state.librarySelection;
      return { ...state, library, librarySelection };
    }
    case "deleteLibrarySoundbank": {
      const library = deleteLibrarySoundbank(state.library, action.id);
      const librarySelection =
        state.librarySelection.soundbankId === action.id
          ? { ...state.librarySelection, soundbankId: null }
          : state.librarySelection;
      return { ...state, library, librarySelection };
    }
    case "togglePlay":
      if (state.screen !== "bar" && state.screen !== "song") return state;
      if (state.playing) return stopPlayback(state);
      return { ...state, playing: true, playOrigin: state.mode, bar: 0, step: 0, queued: emptyQueue() };
    case "tick":
      return tick(state);
    case "createBeat":
      return createBeat(state);
    case "createPad":
      return createPad(state);
    case "saveBeat":
      return saveBeat(state, action.beat);
    case "savePad":
      return savePad(state, action.pad);
    case "addNamedBeat":
      return createNamedBeat(state, action.name, action.notes);
    case "addNamedPad":
      return createNamedPad(state, action.name, action.rows);
    case "addBass":
      return addBass(state, action.name);
    case "renameBeat":
      return renameBeat(state, action.id, action.name);
    case "renamePad":
      return renamePad(state, action.id, action.name);
    case "renameBass":
      return renameBass(state, action.id, action.name);
    case "deleteBeat":
      return deleteBeat(state, action.id);
    case "deletePad":
      return deletePad(state, action.id);
    case "deleteBass":
      return deleteBass(state, action.id);
    case "reset":
      return createInitialState();
    default:
      return state;
  }
}
