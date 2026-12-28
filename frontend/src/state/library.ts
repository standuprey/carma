export type LibraryTab = "audios" | "sounds" | "soundbanks";
export type SoundbankType = "drum" | "pad";
export type SoundbankFilter = "all" | "beats" | "pads";

export const LIBRARY_ROOT = "~/.carma/lib";

export const LIBRARY_TAGS: Record<LibraryTab, string[]> = {
  audios: ["recorded", "loop", "bass", "vocal", "guitar"],
  sounds: ["acoustic", "electronic", "one-shot", "pad", "warm"],
  soundbanks: ["drums", "electronic", "warm", "dark", "break"],
};

export interface LibraryAudio {
  id: string;
  name: string;
  media: string;
  waveform: string;
  duration: string;
  tags: string[];
}

export interface LibrarySound {
  id: string;
  name: string;
  media: string;
  waveform: string;
  tags: string[];
}

export interface LibrarySoundbank {
  id: string;
  name: string;
  type: SoundbankType;
  color: string;
  soundIds: string[];
  tags: string[];
}

export interface LibraryAudioDocument {
  path: string;
  mediaDir: string;
  audios: LibraryAudio[];
}

export interface LibrarySoundDocument {
  path: string;
  mediaDir: string;
  sounds: LibrarySound[];
}

export interface LibrarySoundbankDocument {
  path: string;
  soundbanks: LibrarySoundbank[];
}

export interface LibraryState {
  audios: LibraryAudioDocument;
  sounds: LibrarySoundDocument;
  soundbanks: LibrarySoundbankDocument;
}

export interface LibrarySelection {
  soundId: string | null;
  soundbankId: string | null;
  audioId: string | null;
}

export interface LibraryViewState {
  tab: LibraryTab;
  soundIdFilter: string[] | null;
  filterLabel: string | null;
}

export function createInitialLibraryView(): LibraryViewState {
  return { tab: "audios", soundIdFilter: null, filterLabel: null };
}

export type LibraryTarget =
  | { kind: "soundbank"; id: string }
  | { kind: "sound"; id: string };

const WAVE_1 =
  "M0 12 L8 6 L15 17 L23 4 L31 18 L39 8 L47 16 L55 5 L63 19 L71 9 L79 15 L87 4 L95 18 L103 8 L111 16 L120 11";
const WAVE_2 =
  "M0 14 L10 10 L20 16 L30 8 L40 18 L50 11 L60 15 L70 7 L80 17 L90 12 L100 16 L110 9 L120 13";
const WAVE_3 =
  "M0 12 L6 12 L10 4 L16 20 L22 12 L30 12 L34 6 L40 18 L46 12 L60 12 L66 8 L72 16 L78 12 L120 12";
const WAVE_4 =
  "M0 9 L9 14 L18 7 L27 17 L36 10 L45 15 L54 6 L63 18 L72 11 L81 16 L90 8 L99 15 L108 10 L120 12";

export const LIBRARY_AUDIO_WAVES = [WAVE_1, WAVE_2, WAVE_3, WAVE_4];

export function createInitialLibrary(): LibraryState {
  const audiosRoot = `${LIBRARY_ROOT}/audios`;
  const soundsRoot = `${LIBRARY_ROOT}/sounds`;
  const soundbanksRoot = `${LIBRARY_ROOT}/soundbanks`;

  return {
    audios: {
      path: `${audiosRoot}/audios.json`,
      mediaDir: `${audiosRoot}/media`,
      audios: [
        { id: "take-1", name: "Take 1", media: `${audiosRoot}/media/take-1.wav`, waveform: WAVE_1, duration: "0:12", tags: ["bass", "recorded"] },
        { id: "take-2", name: "Take 2", media: `${audiosRoot}/media/take-2.wav`, waveform: WAVE_2, duration: "0:08", tags: ["bass", "recorded"] },
        { id: "take-3", name: "Take 3", media: `${audiosRoot}/media/take-3.wav`, waveform: WAVE_3, duration: "0:16", tags: ["bass", "recorded", "loop"] },
        { id: "rain-loop", name: "Rain Loop", media: `${audiosRoot}/media/rain-loop.wav`, waveform: WAVE_4, duration: "0:30", tags: ["outdoor", "loop"] },
        { id: "vocal-hum", name: "Vocal Hum", media: `${audiosRoot}/media/vocal-hum.wav`, waveform: WAVE_1, duration: "0:09", tags: ["vocal", "recorded"] },
        { id: "drum-bus", name: "Drum Bus", media: `${audiosRoot}/media/drum-bus.wav`, waveform: WAVE_2, duration: "0:14", tags: ["drums", "loop"] },
        { id: "guitar-sketch", name: "Guitar Sketch", media: `${audiosRoot}/media/guitar-sketch.wav`, waveform: WAVE_3, duration: "0:11", tags: ["guitar", "recorded"] },
      ],
    },
    sounds: {
      path: `${soundsRoot}/sounds.json`,
      mediaDir: `${soundsRoot}/media`,
      sounds: [
        { id: "rust-kick", name: "Rust Kick", media: `${soundsRoot}/media/rust-kick.wav`, waveform: WAVE_3, tags: ["kick", "acoustic", "one-shot"] },
        { id: "rust-snare", name: "Rust Snare", media: `${soundsRoot}/media/rust-snare.wav`, waveform: WAVE_4, tags: ["snare", "acoustic"] },
        { id: "rust-hat", name: "Rust Hat", media: `${soundsRoot}/media/rust-hat.wav`, waveform: WAVE_1, tags: ["hat", "acoustic", "one-shot"] },
        { id: "glass-bell", name: "Glass Bell", media: `${soundsRoot}/media/glass-bell.wav`, waveform: WAVE_2, tags: ["bell", "electronic"] },
        { id: "moss-chord", name: "Moss Chord", media: `${soundsRoot}/media/moss-chord.wav`, waveform: WAVE_1, tags: ["chords", "warm", "pad"] },
        { id: "ember-drone", name: "Ember Drone", media: `${soundsRoot}/media/ember-drone.wav`, waveform: WAVE_2, tags: ["drone", "dark", "pad"] },
        { id: "field-snare", name: "Field Snare", media: `${soundsRoot}/media/field-snare.wav`, waveform: WAVE_3, tags: ["snare", "one-shot"] },
      ],
    },
    soundbanks: {
      path: `${soundbanksRoot}/soundbanks.json`,
      soundbanks: [
        { id: "rust-kit", name: "Rust Kit", type: "drum", color: "#e07a5f", soundIds: ["rust-kick", "rust-snare", "rust-hat"], tags: ["drums", "acoustic"] },
        { id: "glass-kit", name: "Glass Kit", type: "drum", color: "#9b8ce8", soundIds: ["glass-bell", "ember-drone"], tags: ["drums", "electronic"] },
        { id: "deep-kit", name: "Deep Kit", type: "drum", color: "#4fb8a6", soundIds: ["moss-chord", "ember-drone"], tags: ["drums", "deep"] },
        { id: "break-kit", name: "Break Kit", type: "drum", color: "#6aa7e8", soundIds: ["rust-snare", "rust-hat", "rust-kick"], tags: ["drums", "break"] },
        { id: "moss-pad", name: "Moss Pad", type: "pad", color: "#9fbfa9", soundIds: ["moss-chord"], tags: ["pad", "warm"] },
        { id: "ember-pad", name: "Ember Pad", type: "pad", color: "#e8b86a", soundIds: ["ember-drone"], tags: ["pad", "dark"] },
        { id: "night-pad", name: "Night Pad", type: "pad", color: "#8e8ea8", soundIds: ["glass-bell"], tags: ["pad", "dark"] },
        { id: "dust-pad", name: "Dust Pad", type: "pad", color: "#c9a87c", soundIds: ["moss-chord"], tags: ["pad", "dusty"] },
      ],
    },
  };
}

export function soundbankTypeLabel(type: SoundbankType): "Beat" | "Pad" {
  return type === "drum" ? "Beat" : "Pad";
}

export function filterLibraryEntries<T extends { name: string; tags: string[] }>(
  entries: T[],
  query: string,
  activeTags: string[],
): T[] {
  const needle = query.trim().toLowerCase();
  return entries.filter((entry) => {
    const text = `${entry.name} ${entry.tags.join(" ")}`.toLowerCase();
    const matchesQuery = needle.length === 0 || text.includes(needle);
    const matchesTags = activeTags.every((tag) => entry.tags.includes(tag));
    return matchesQuery && matchesTags;
  });
}

export function filterSoundbanksByType(banks: LibrarySoundbank[], filter: SoundbankFilter): LibrarySoundbank[] {
  if (filter === "beats") return banks.filter((bank) => bank.type === "drum");
  if (filter === "pads") return banks.filter((bank) => bank.type === "pad");
  return banks;
}

export function findFirstSoundbankForSound(library: LibraryState, soundId: string): LibrarySoundbank | null {
  return library.soundbanks.soundbanks.find((bank) => bank.soundIds.includes(soundId)) ?? null;
}

export function resolveSoundbankTarget(
  library: LibraryState,
  target: LibraryTarget,
): { soundId: string | null; soundbankId: string | null } {
  if (target.kind === "soundbank") {
    const bank = library.soundbanks.soundbanks.find((item) => item.id === target.id) ?? null;
    if (!bank) return { soundId: null, soundbankId: null };
    return {
      soundId: bank.type === "pad" ? (bank.soundIds[0] ?? null) : null,
      soundbankId: bank.id,
    };
  }

  const sound = library.sounds.sounds.find((item) => item.id === target.id);
  if (!sound) return { soundId: null, soundbankId: null };
  const bank = findFirstSoundbankForSound(library, sound.id);
  return { soundId: sound.id, soundbankId: bank?.id ?? null };
}

function uniqueLibraryId(existing: Set<string>, fileName: string, fallback: string): string {
  const stem =
    fileName
      .replace(/\.[^.]+$/, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || fallback;
  let id = stem;
  let suffix = 1;
  while (existing.has(id)) {
    id = `${stem}-${suffix}`;
    suffix += 1;
  }
  return id;
}

export function importLibraryAudio(library: LibraryState, fileName: string): { library: LibraryState; id: string } {
  const ids = new Set(library.audios.audios.map((audio) => audio.id));
  const id = uniqueLibraryId(ids, fileName, "audio");
  const audio: LibraryAudio = {
    id,
    name: fileName,
    media: `${library.audios.mediaDir}/${fileName}`,
    waveform: WAVE_4,
    duration: "0:00",
    tags: ["imported"],
  };
  return {
    id,
    library: {
      ...library,
      audios: { ...library.audios, audios: [...library.audios.audios, audio] },
    },
  };
}

export function importLibrarySound(library: LibraryState, fileName: string): { library: LibraryState; id: string } {
  const ids = new Set(library.sounds.sounds.map((sound) => sound.id));
  const id = uniqueLibraryId(ids, fileName, "sound");
  const sound: LibrarySound = {
    id,
    name: fileName,
    media: `${library.sounds.mediaDir}/${fileName}`,
    waveform: WAVE_1,
    tags: ["imported"],
  };
  return {
    id,
    library: {
      ...library,
      sounds: { ...library.sounds, sounds: [...library.sounds.sounds, sound] },
    },
  };
}

export function deleteLibraryAudio(library: LibraryState, id: string): LibraryState {
  return {
    ...library,
    audios: { ...library.audios, audios: library.audios.audios.filter((audio) => audio.id !== id) },
  };
}

export function deleteLibrarySound(library: LibraryState, id: string): LibraryState {
  return {
    ...library,
    sounds: { ...library.sounds, sounds: library.sounds.sounds.filter((sound) => sound.id !== id) },
    soundbanks: {
      ...library.soundbanks,
      soundbanks: library.soundbanks.soundbanks.map((bank) => ({
        ...bank,
        soundIds: bank.soundIds.filter((soundId) => soundId !== id),
      })),
    },
  };
}

export function deleteLibrarySoundbank(library: LibraryState, id: string): LibraryState {
  return {
    ...library,
    soundbanks: {
      ...library.soundbanks,
      soundbanks: library.soundbanks.soundbanks.filter((bank) => bank.id !== id),
    },
  };
}
