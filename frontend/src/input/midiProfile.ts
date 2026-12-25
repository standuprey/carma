import type { Command } from "./commands";

export interface MidiControlMessage {
  kind: "noteOn" | "noteOff" | "controlChange";
  channel: number;
  note?: number;
  controller?: number;
  value: number;
}

export interface MidiBinding {
  note: number;
  command: Command;
}

/**
 * Initial fixed control-surface profile: notes starting at C2 (36).
 * Velocity 0 is treated as note off, so only note-on with velocity > 0 fires.
 */
export const DEFAULT_MIDI_PROFILE: MidiBinding[] = [
  { note: 36, command: { type: "transport.togglePlay" } },
  { note: 37, command: { type: "mode.set", mode: "bar" } },
  { note: 38, command: { type: "mode.set", mode: "song" } },
  { note: 39, command: { type: "select.prev", section: "beat" } },
  { note: 40, command: { type: "select.next", section: "beat" } },
  { note: 41, command: { type: "select.prev", section: "pad" } },
  { note: 42, command: { type: "select.next", section: "pad" } },
  { note: 43, command: { type: "select.prev", section: "bass" } },
  { note: 44, command: { type: "select.next", section: "bass" } },
  { note: 45, command: { type: "timeline.nextLength" } },
  { note: 46, command: { type: "rows.nextSize", variant: "beat" } },
  { note: 47, command: { type: "rows.nextSize", variant: "pad" } },
  { note: 48, command: { type: "pattern.save", variant: "beat" } },
  { note: 49, command: { type: "pattern.reset", variant: "beat" } },
  { note: 50, command: { type: "pattern.save", variant: "pad" } },
  { note: 51, command: { type: "pattern.reset", variant: "pad" } },
];

export function commandForMidiMessage(
  message: MidiControlMessage,
  profile: MidiBinding[] = DEFAULT_MIDI_PROFILE,
): Command | null {
  if (message.kind !== "noteOn" || message.note === undefined || message.value <= 0) {
    return null;
  }
  return profile.find((binding) => binding.note === message.note)?.command ?? null;
}
