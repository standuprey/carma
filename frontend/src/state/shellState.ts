import {
  CHAIN_BARS,
  STEPS_PER_BAR,
  createInitialFixtures,
  nextBeatLabel,
  type Fixtures,
  type Mode,
  type Section,
} from "./fixtures";

export { STEPS_PER_BAR, TICK_MS } from "./fixtures";

export interface QueueState {
  beat: string | null;
  pad: string | null;
  bass: string | null;
}

export interface ShellState {
  fixtures: Fixtures;
  selection: Record<Section, string>;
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
  | { type: "togglePlay" }
  | { type: "tick" }
  | { type: "createBeat" }
  | { type: "createPad" }
  | { type: "addBass"; name: string }
  | { type: "reset" };

function emptyQueue(): QueueState {
  return { beat: null, pad: null, bass: null };
}

export function createInitialState(): ShellState {
  return {
    fixtures: createInitialFixtures(),
    selection: { beat: "beat-a", pad: "pad-a", bass: "bass-1" },
    mode: "design",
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
  const shouldQueue = state.mode === "chain" && state.playing && state.playOrigin === "chain";
  return {
    ...state,
    selection,
    queued: shouldQueue ? { ...state.queued, [section]: id } : state.queued,
  };
}

function createBeat(state: ShellState): ShellState {
  const current = state.fixtures.beats.find((beat) => beat.id === state.selection.beat) ?? state.fixtures.beats[0];
  const label = nextBeatLabel(state.fixtures.beats);
  const beat = {
    id: `beat-${label.toLowerCase()}`,
    label,
    name: "New beat",
    steps: {
      kick: [...current.steps.kick],
      snare: [...current.steps.snare],
      hat: [...current.steps.hat],
      perc: [...current.steps.perc],
    },
  };
  return {
    ...state,
    fixtures: { ...state.fixtures, beats: [...state.fixtures.beats, beat] },
    selection: { ...state.selection, beat: beat.id },
    mode: "design",
  };
}

function createPad(state: ShellState): ShellState {
  const current = state.fixtures.pads.find((pad) => pad.id === state.selection.pad) ?? state.fixtures.pads[0];
  const label = nextBeatLabel(state.fixtures.pads);
  const pad = { id: `pad-${label.toLowerCase()}`, label, name: "New pad", pads: [...current.pads] };
  return {
    ...state,
    fixtures: { ...state.fixtures, pads: [...state.fixtures.pads, pad] },
    selection: { ...state.selection, pad: pad.id },
    mode: "design",
  };
}

function addBass(state: ShellState, name: string): ShellState {
  const count = state.fixtures.bassTakes.length + 1;
  const take = { id: `bass-${count}`, label: `T${count}`, name, waveform: state.fixtures.bassTakes[0].waveform };
  const withTake = {
    ...state,
    fixtures: { ...state.fixtures, bassTakes: [...state.fixtures.bassTakes, take] },
  };
  return selectItem(withTake, "bass", take.id);
}

function tick(state: ShellState): ShellState {
  if (!state.playing) return state;
  let step = state.step + 1;
  let bar = state.bar;
  let fixtures = state.fixtures;
  let queued = state.queued;
  if (step >= STEPS_PER_BAR) {
    step = 0;
    bar = (bar + 1) % CHAIN_BARS;
    if (queued.beat || queued.pad || queued.bass) {
      const chain = { ...fixtures.chain };
      (["beat", "pad", "bass"] as Section[]).forEach((section) => {
        const id = queued[section];
        if (id) {
          chain[section] = [...chain[section]];
          chain[section][bar] = id;
        }
      });
      fixtures = { ...fixtures, chain };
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
      if (state.mode === action.mode) return state;
      const next = { ...state, mode: action.mode };
      if (state.playing && action.mode === "chain" && state.playOrigin === "design") {
        return stopPlayback(next);
      }
      return next;
    }
    case "togglePlay":
      if (state.playing) return stopPlayback(state);
      return { ...state, playing: true, playOrigin: state.mode, bar: 0, step: 0, queued: emptyQueue() };
    case "tick":
      return tick(state);
    case "createBeat":
      return createBeat(state);
    case "createPad":
      return createPad(state);
    case "addBass":
      return addBass(state, action.name);
    case "reset":
      return createInitialState();
    default:
      return state;
  }
}
