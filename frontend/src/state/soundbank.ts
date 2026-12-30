import type { LibrarySound, LibrarySoundbank, LibraryState, SoundbankType } from "./library";

export const PAD_KEY_NOTES = [
  "C3",
  "C#3",
  "D3",
  "D#3",
  "E3",
  "F3",
  "F#3",
  "G3",
  "G#3",
  "A3",
  "A#3",
  "B3",
] as const;

export type PadKeyNote = (typeof PAD_KEY_NOTES)[number];

export const DRUM_PAD_COUNT = 8;
export const DEFAULT_PLUGIN_SLOTS = ["plugin1", "plugin2", "plugin3"] as const;

export type SoundbankAssignmentTarget =
  | { kind: "key"; note: PadKeyNote }
  | { kind: "pad"; index: number };

export interface SoundbankEditorState {
  pitchBySound: Record<string, string | null>;
  keysByBank: Record<string, Record<string, string | null>>;
  padsByBank: Record<string, Record<string, string | null>>;
  pluginSlotsByBank: Record<string, string[]>;
  pendingPromptByBank: Record<string, string | null>;
  pluginSlotsBySound: Record<string, string[]>;
  pendingPromptBySound: Record<string, string | null>;
}

const PAD_KEY_SEED_ORDER: PadKeyNote[] = [
  "E3",
  "C3",
  "D3",
  "F3",
  "G3",
  "A3",
  "B3",
  "G#3",
  "A#3",
  "C#3",
  "D#3",
  "F#3",
];

const INITIAL_PITCH_BY_SOUND: Record<string, string> = {
  "moss-chord": "G3",
  "ember-drone": "C3",
  "glass-bell": "A4",
};

const DETECTED_PITCH_BY_SOUND: Record<string, string> = {
  "rust-kick": "C2",
  "rust-snare": "D3",
  "rust-hat": "F#4",
  "glass-bell": "A4",
  "moss-chord": "G3",
  "ember-drone": "C3",
  "field-snare": "D3",
};

export function emptyKeyAssignments(): Record<string, string | null> {
  return Object.fromEntries(PAD_KEY_NOTES.map((note) => [note, null]));
}

export function emptyPadAssignments(): Record<string, string | null> {
  return Object.fromEntries(Array.from({ length: DRUM_PAD_COUNT }, (_, index) => [String(index), null]));
}

export function defaultSoundbankName(type: SoundbankType): string {
  return type === "pad" ? "New Pad Bank" : "New Drum Bank";
}

export function createInitialSoundbankEditor(library: LibraryState): SoundbankEditorState {
  const keysByBank: Record<string, Record<string, string | null>> = {};
  const padsByBank: Record<string, Record<string, string | null>> = {};
  const pluginSlotsByBank: Record<string, string[]> = {};
  const pendingPromptByBank: Record<string, string | null> = {};
  const pluginSlotsBySound: Record<string, string[]> = {};
  const pendingPromptBySound: Record<string, string | null> = {};

  for (const bank of library.soundbanks.soundbanks) {
    const keys = emptyKeyAssignments();
    const pads = emptyPadAssignments();
    if (bank.type === "pad") {
      bank.soundIds.forEach((soundId, index) => {
        const note = PAD_KEY_SEED_ORDER[index];
        if (note) keys[note] = soundId;
      });
    } else {
      bank.soundIds.forEach((soundId, index) => {
        if (index < DRUM_PAD_COUNT) pads[String(index)] = soundId;
      });
    }
    keysByBank[bank.id] = keys;
    padsByBank[bank.id] = pads;
    pluginSlotsByBank[bank.id] = [...DEFAULT_PLUGIN_SLOTS];
    pendingPromptByBank[bank.id] = null;
  }

  const pitchBySound: Record<string, string | null> = {};
  for (const sound of library.sounds.sounds) {
    pitchBySound[sound.id] = INITIAL_PITCH_BY_SOUND[sound.id] ?? null;
    pluginSlotsBySound[sound.id] = [...DEFAULT_PLUGIN_SLOTS];
    pendingPromptBySound[sound.id] = null;
  }

  return {
    pitchBySound,
    keysByBank,
    padsByBank,
    pluginSlotsByBank,
    pendingPromptByBank,
    pluginSlotsBySound,
    pendingPromptBySound,
  };
}

export function addBankEditorEntries(editor: SoundbankEditorState, bankId: string): SoundbankEditorState {
  return {
    ...editor,
    keysByBank: { ...editor.keysByBank, [bankId]: emptyKeyAssignments() },
    padsByBank: { ...editor.padsByBank, [bankId]: emptyPadAssignments() },
    pluginSlotsByBank: { ...editor.pluginSlotsByBank, [bankId]: [...DEFAULT_PLUGIN_SLOTS] },
    pendingPromptByBank: { ...editor.pendingPromptByBank, [bankId]: null },
  };
}

export function collectBankSoundIds(
  keys: Record<string, string | null>,
  pads: Record<string, string | null>,
): string[] {
  const ids = new Set<string>();
  for (const soundId of Object.values(keys)) {
    if (soundId) ids.add(soundId);
  }
  for (const soundId of Object.values(pads)) {
    if (soundId) ids.add(soundId);
  }
  return [...ids];
}

export function detectSoundPitch(sound: LibrarySound): string {
  return DETECTED_PITCH_BY_SOUND[sound.id] ?? "C3";
}

export function nextPluginSlotName(slots: string[]): string {
  let highest = 0;
  for (const slot of slots) {
    const match = /^plugin(\d+)$/.exec(slot);
    if (match) highest = Math.max(highest, Number(match[1]));
  }
  return `plugin${Math.max(highest, slots.length) + 1}`;
}

export function uniqueNewBankId(banks: LibrarySoundbank[]): string {
  const used = new Set(banks.map((bank) => bank.id));
  let suffix = 1;
  while (used.has(`new-bank-${suffix}`)) suffix += 1;
  return `new-bank-${suffix}`;
}
