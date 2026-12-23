import { describe, expect, it } from "vitest";
import { createInitialState, reducer, STEPS_PER_BAR } from "./shellState";
import type { ShellState } from "./shellState";

function advanceBar(state: ShellState): ShellState {
  let next = state;
  for (let i = 0; i < STEPS_PER_BAR; i += 1) {
    next = reducer(next, { type: "tick" });
  }
  return next;
}

describe("shell state", () => {
  it("starts from the fixed sample fixtures in Design mode", () => {
    const state = createInitialState();
    expect(state.mode).toBe("design");
    expect(state.playing).toBe(false);
    expect(state.selection).toEqual({ beat: "beat-a", pad: "pad-a", bass: "bass-1" });
    expect(state.fixtures.chain.beat).toEqual(["beat-a", "beat-a", "beat-b", "beat-a", "beat-a", "beat-c", "beat-a", "beat-a"]);
    expect(state.fixtures.chain.pad).toEqual(["pad-a", "pad-a", "pad-a", "pad-a", "pad-b", "pad-b", "pad-b", "pad-b"]);
    expect(state.fixtures.chain.bass).toEqual(["bass-1", "bass-1", "bass-1", "bass-2", "bass-2", "bass-2", "bass-2", "bass-2"]);
  });

  it("selects a library item without queueing in Design mode", () => {
    const state = reducer(createInitialState(), { type: "select", section: "beat", id: "beat-b" });
    expect(state.selection.beat).toBe("beat-b");
    expect(state.queued).toEqual({ beat: null, pad: null, bass: null });
  });

  it("stops playback when Design play switches to Chain", () => {
    const playing = reducer(createInitialState(), { type: "togglePlay" });
    expect(playing.playing).toBe(true);
    expect(playing.playOrigin).toBe("design");
    const chained = reducer(playing, { type: "setMode", mode: "chain" });
    expect(chained.mode).toBe("chain");
    expect(chained.playing).toBe(false);
    expect(chained.playOrigin).toBeNull();
  });

  it("keeps the Chain clock running in Design and rejoins the chain in sync", () => {
    let state = createInitialState();
    state = reducer(state, { type: "setMode", mode: "chain" });
    state = reducer(state, { type: "togglePlay" });
    state = reducer(state, { type: "tick" });
    state = reducer(state, { type: "setMode", mode: "design" });
    expect(state.playing).toBe(true);
    expect(state.mode).toBe("design");
    expect(state.step).toBe(1);
    state = reducer(state, { type: "tick" });
    state = reducer(state, { type: "setMode", mode: "chain" });
    expect(state.playing).toBe(true);
    expect(state.mode).toBe("chain");
    expect(state.step).toBe(2);
    expect(state.bar).toBe(0);
  });

  it("queues a Chain selection while playing and takes over at the next bar", () => {
    let state = createInitialState();
    state = reducer(state, { type: "setMode", mode: "chain" });
    state = reducer(state, { type: "togglePlay" });
    state = reducer(state, { type: "select", section: "beat", id: "beat-c" });
    expect(state.queued.beat).toBe("beat-c");
    expect(state.fixtures.chain.beat[1]).toBe("beat-a");
    state = advanceBar(state);
    expect(state.bar).toBe(1);
    expect(state.fixtures.chain.beat[1]).toBe("beat-c");
    expect(state.queued.beat).toBeNull();
  });

  it("adds in-memory entries and resets to the fixed fixtures", () => {
    let state = reducer(createInitialState(), { type: "createBeat" });
    expect(state.mode).toBe("design");
    expect(state.fixtures.beats).toHaveLength(4);
    const newBeat = state.fixtures.beats[3];
    expect(newBeat.name).toBe("New beat");
    expect(state.selection.beat).toBe(newBeat.id);

    state = reducer(state, { type: "createPad" });
    const newPad = state.fixtures.pads[3];
    expect(newPad.name).toBe("New pad");
    expect(state.selection.pad).toBe(newPad.id);

    state = reducer(state, { type: "addBass", name: "session.wav" });
    const newTake = state.fixtures.bassTakes[3];
    expect(newTake.name).toBe("session.wav");
    expect(newTake.label).toBe("T4");
    expect(state.selection.bass).toBe(newTake.id);

    state = reducer(state, { type: "reset" });
    expect(state).toEqual(createInitialState());
  });
});
