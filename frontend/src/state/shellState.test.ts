import { describe, expect, it } from "vitest";
import { createInitialLibrary } from "./library";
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
  it("starts from the fixed sample fixtures in Bar mode", () => {
    const state = createInitialState();
    expect(state.mode).toBe("bar");
    expect(state.playing).toBe(false);
    expect(state.selection).toEqual({ beat: "beat-a", pad: "pad-a", bass: "bass-1" });
    expect(state.fixtures.song).toEqual({ beat: [], pad: [], bass: [] });
  });

  it("adds repeated Song clips in order", () => {
    let state = createInitialState();
    state = reducer(state, { type: "addSongClip", section: "beat", itemId: "beat-b", repeat: 16 });
    state = reducer(state, { type: "addSongClip", section: "beat", itemId: "beat-a", repeat: 4 });
    expect(state.fixtures.song.beat.map((clip) => ({ itemId: clip.itemId, repeat: clip.repeat }))).toEqual([
      { itemId: "beat-b", repeat: 16 },
      { itemId: "beat-a", repeat: 4 },
    ]);
    expect(state.fixtures.song.pad).toEqual([]);
  });

  it("selects a library item without queueing in Bar mode", () => {
    const state = reducer(createInitialState(), { type: "select", section: "beat", id: "beat-b" });
    expect(state.selection.beat).toBe("beat-b");
    expect(state.queued).toEqual({ beat: null, pad: null, bass: null });
  });

  it("stops playback when Bar play switches to Song", () => {
    const playing = reducer(createInitialState(), { type: "togglePlay" });
    expect(playing.playing).toBe(true);
    expect(playing.playOrigin).toBe("bar");
    const songs = reducer(playing, { type: "setMode", mode: "song" });
    expect(songs.mode).toBe("song");
    expect(songs.playing).toBe(false);
    expect(songs.playOrigin).toBeNull();
  });

  it("keeps the Song clock running in Bar and rejoins the song in sync", () => {
    let state = createInitialState();
    state = reducer(state, { type: "setMode", mode: "song" });
    state = reducer(state, { type: "togglePlay" });
    state = reducer(state, { type: "tick" });
    state = reducer(state, { type: "setMode", mode: "bar" });
    expect(state.playing).toBe(true);
    expect(state.mode).toBe("bar");
    expect(state.step).toBe(1);
    state = reducer(state, { type: "tick" });
    state = reducer(state, { type: "setMode", mode: "song" });
    expect(state.playing).toBe(true);
    expect(state.mode).toBe("song");
    expect(state.step).toBe(2);
    expect(state.bar).toBe(0);
  });

  it("queues a Song selection while playing and takes over at the next bar", () => {
    let state = createInitialState();
    state = reducer(state, { type: "setMode", mode: "song" });
    state = reducer(state, { type: "togglePlay" });
    state = reducer(state, { type: "select", section: "beat", id: "beat-c" });
    expect(state.queued.beat).toBe("beat-c");
    expect(state.fixtures.song.beat).toEqual([]);
    state = advanceBar(state);
    expect(state.bar).toBe(1);
    expect(state.fixtures.song.beat).toHaveLength(1);
    expect(state.fixtures.song.beat[0]).toMatchObject({ itemId: "beat-c", repeat: 1 });
    expect(state.queued.beat).toBeNull();
  });

  it("tracks the active screen and returns from placeholders to the previous mode", () => {
    let state = createInitialState();
    expect(state.screen).toBe("bar");
    expect(state.lastMode).toBe("bar");

    state = reducer(state, { type: "setMode", mode: "song" });
    expect(state.screen).toBe("song");
    state = reducer(state, { type: "openScreen", screen: "rec" });
    expect(state.screen).toBe("rec");
    expect(state.lastMode).toBe("song");
    expect(state.playing).toBe(false);
    state = reducer(state, { type: "openScreen", screen: "bar" });
    expect(state.screen).toBe("bar");
    expect(state.mode).toBe("bar");
  });

  it("keeps ids unique after deleting a bass take and replaces deleted song lane slots", () => {
    let state = createInitialState();
    state = reducer(state, { type: "deleteBass", id: "bass-2" });
    state = reducer(state, { type: "addBass", name: "session.wav" });
    const ids = state.fixtures.bassTakes.map((take) => take.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toHaveLength(3);

    state = reducer(state, { type: "setMode", mode: "song" });
    state = reducer(state, { type: "togglePlay" });
    state = reducer(state, { type: "select", section: "beat", id: "beat-c" });
    expect(state.queued.beat).toBe("beat-c");
    state = reducer(state, { type: "deleteBeat", id: "beat-c" });
    expect(state.queued.beat).toBeNull();
    state = reducer(state, { type: "addSongClip", section: "beat", itemId: "beat-c", repeat: 2 });
    state = reducer(state, { type: "deleteBeat", id: "beat-c" });
    expect(state.fixtures.song.beat.every((clip) => state.fixtures.beats.some((beat) => beat.id === clip.itemId))).toBe(true);
    expect(state.fixtures.song.beat[0]).toMatchObject({ itemId: "beat-a", repeat: 2 });
  });

  it("synchronizes soundbank sound ids with the active Drum or Pad surface on type changes", () => {
    const base = createInitialLibrary();
    const library = {
      ...base,
      sounds: {
        ...base.sounds,
        sounds: ["rust-kick", "rust-snare", "rust-hat", "ember-drone"].map((id) => ({
          id,
          name: id,
          media: `${id}.wav`,
          waveform: "M0 12 L120 12",
          duration: "0:02",
          tags: [],
        })),
      },
      soundbanks: {
        ...base.soundbanks,
        soundbanks: [
          {
            id: "rust-kit",
            name: "Rust Kit",
            type: "drum" as const,
            color: "#e07a5f",
            soundIds: ["rust-kick", "rust-snare", "rust-hat"],
            tags: [],
          },
        ],
      },
    };
    let state = reducer(createInitialState(), { type: "setLibrary", library });
    state = reducer(state, { type: "openLibrarySoundbank", target: { kind: "soundbank", id: "rust-kit" } });
    expect(state.library.soundbanks.soundbanks.find((bank) => bank.id === "rust-kit")?.soundIds).toEqual([
      "rust-kick",
      "rust-snare",
      "rust-hat",
    ]);

    state = reducer(state, { type: "setSoundbankType", bankType: "pad" });
    expect(state.library.soundbanks.soundbanks.find((bank) => bank.id === "rust-kit")?.soundIds).toEqual([]);

    state = reducer(state, { type: "assignSound", target: { kind: "key", note: "D3" }, soundId: "ember-drone" });
    expect(state.library.soundbanks.soundbanks.find((bank) => bank.id === "rust-kit")?.soundIds).toEqual([
      "ember-drone",
    ]);

    state = reducer(state, { type: "setSoundbankType", bankType: "drum" });
    expect(state.library.soundbanks.soundbanks.find((bank) => bank.id === "rust-kit")?.soundIds).toEqual([
      "rust-kick",
      "rust-snare",
      "rust-hat",
    ]);
  });

  it("adds in-memory entries and resets to the fixed fixtures", () => {
    let state = reducer(createInitialState(), { type: "createBeat" });
    expect(state.mode).toBe("bar");
    expect(state.fixtures.beats).toHaveLength(4);
    const newBeat = state.fixtures.beats[3];
    expect(newBeat.name).toBe("Beat D");
    expect(state.selection.beat).toBe(newBeat.id);

    state = reducer(state, { type: "createPad" });
    const newPad = state.fixtures.pads[3];
    expect(newPad.name).toBe("Pad D");
    expect(state.selection.pad).toBe(newPad.id);

    state = reducer(state, { type: "addBass", name: "session.wav" });
    const newTake = state.fixtures.bassTakes[3];
    expect(newTake.name).toBe("session.wav");
    expect(newTake.label).toBe("D");
    expect(state.selection.bass).toBe(newTake.id);

    state = reducer(state, { type: "reset" });
    expect(state).toEqual(createInitialState());
  });
});
