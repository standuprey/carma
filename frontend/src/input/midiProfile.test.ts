import { describe, expect, it } from "vitest";
import { commandForMidiMessage } from "./midiProfile";

describe("default MIDI control profile", () => {
  it("maps note on to the shipped commands", () => {
    expect(
      commandForMidiMessage({ kind: "noteOn", channel: 0, note: 36, value: 100 }),
    ).toEqual({ type: "transport.togglePlay" });
    expect(
      commandForMidiMessage({ kind: "noteOn", channel: 0, note: 48, value: 100 }),
    ).toEqual({ type: "pattern.save", variant: "beat" });
    expect(
      commandForMidiMessage({ kind: "noteOn", channel: 0, note: 51, value: 100 }),
    ).toEqual({ type: "pattern.reset", variant: "pad" });
  });

  it("ignores note off, zero velocity and unmapped notes", () => {
    expect(commandForMidiMessage({ kind: "noteOff", channel: 0, note: 36, value: 0 })).toBeNull();
    expect(commandForMidiMessage({ kind: "noteOn", channel: 0, note: 36, value: 0 })).toBeNull();
    expect(commandForMidiMessage({ kind: "noteOn", channel: 0, note: 99, value: 100 })).toBeNull();
    expect(
      commandForMidiMessage({ kind: "controlChange", channel: 0, controller: 7, value: 100 }),
    ).toBeNull();
  });
});
