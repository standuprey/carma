import { libraryMediaPath, runCarma } from "../platform";
import { registerLibraryFallback } from "./libraryFallback";
import { getWavInfo } from "./wav";

registerLibraryFallback();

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
  durationSeconds?: number;
  frames?: number;
  sampleRate?: number;
  channels?: number;
  tags: string[];
}

export interface LibrarySound {
  id: string;
  name: string;
  media: string;
  waveform: string;
  duration: string;
  durationSeconds?: number;
  frames?: number;
  sampleRate?: number;
  channels?: number;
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
      audios: [],
    },
    sounds: {
      path: `${soundsRoot}/sounds.json`,
      mediaDir: `${soundsRoot}/media`,
      sounds: [],
    },
    soundbanks: {
      path: `${soundbanksRoot}/soundbanks.json`,
      soundbanks: [],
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
    duration: "0:00",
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


interface RawAudio {
  id: string;
  name: string;
  path: string;
  sample_rate: number;
  channels: number;
  frames: number;
}

interface RawSound {
  id: string;
  name: string;
  path: string;
  gain?: number;
  note?: number;
}

interface RawBank {
  id: string;
  name: string;
  type: SoundbankType;
  color: string;
  keys: { key: number; sound: string; gain?: number }[];
}

async function loadAudioCatalog(): Promise<LibraryAudio[]> {
  const response = await runCarma<{ audios: RawAudio[] }>(["audio", "list"]);
  return Promise.all(
    response.audios.map(async (entry) => {
      const media = await libraryMediaPath("audios", entry.path);
      const info = await getWavInfo(media);
      return {
        id: entry.id,
        name: entry.name,
        media,
        waveform: info.waveform,
        duration: info.duration,
        durationSeconds: info.durationSeconds,
        frames: info.frames,
        sampleRate: info.sampleRate,
        channels: info.channels,
        tags: [],
      };
    }),
  );
}

async function loadSoundCatalog(): Promise<LibrarySound[]> {
  const response = await runCarma<{ sounds: RawSound[] }>(["sound", "list"]);
  return Promise.all(
    response.sounds.map(async (entry) => {
      const media = await libraryMediaPath("sounds", entry.path);
      const info = await getWavInfo(media);
      return {
        id: entry.id,
        name: entry.name,
        media,
        waveform: info.waveform,
        duration: info.duration,
        durationSeconds: info.durationSeconds,
        frames: info.frames,
        sampleRate: info.sampleRate,
        channels: info.channels,
        tags: [],
      };
    }),
  );
}

function loadSoundbankCatalog(entries: RawBank[]): LibrarySoundbank[] {
  return entries.map((bank) => ({
    id: bank.id,
    name: bank.name,
    type: bank.type,
    color: bank.color,
    soundIds: Array.from(new Set(bank.keys.map((key) => key.sound))),
    tags: [],
  }));
}

export async function loadLibrary(): Promise<LibraryState> {
  const [audios, sounds, banks] = await Promise.all([
    loadAudioCatalog(),
    loadSoundCatalog(),
    runCarma<{ soundbanks: RawBank[] }>(["soundbank", "list"]),
  ]);
  const current = createInitialLibrary();
  return {
    audios: { ...current.audios, audios },
    sounds: { ...current.sounds, sounds },
    soundbanks: { ...current.soundbanks, soundbanks: loadSoundbankCatalog(banks.soundbanks) },
  };
}

export async function refreshLibrary(): Promise<LibraryState> {
  return loadLibrary();
}

export async function importAudioFile(filePath: string, name?: string): Promise<LibraryState> {
  const label = name ?? filePath.split(/[\\/]/).pop() ?? filePath;
  await runCarma(["audio", "add", label, filePath]);
  return loadLibrary();
}

export async function importSoundFile(filePath: string, name?: string): Promise<LibraryState> {
  const label = name ?? filePath.split(/[\\/]/).pop() ?? filePath;
  await runCarma(["sound", "add", label, filePath]);
  return loadLibrary();
}

export async function deleteAudioCommand(id: string): Promise<LibraryState> {
  await runCarma(["audio", "remove", id]);
  return loadLibrary();
}

export async function deleteSoundCommand(id: string): Promise<LibraryState> {
  await runCarma(["sound", "remove", id]);
  return loadLibrary();
}

export async function deleteSoundbankCommand(id: string): Promise<LibraryState> {
  await runCarma(["soundbank", "remove", id]);
  return loadLibrary();
}

export async function renameAudioCommand(id: string, name: string): Promise<LibraryState> {
  await runCarma(["audio", "set", id, "--name", name]);
  return loadLibrary();
}

export async function renameSoundCommand(id: string, name: string): Promise<LibraryState> {
  await runCarma(["sound", "set", id, "--name", name]);
  return loadLibrary();
}

export async function saveAudioWavCommand(id: string, wavPath: string): Promise<LibraryState> {
  await runCarma(["audio", "set", id, "--file", wavPath]);
  return loadLibrary();
}

export async function saveSoundWavCommand(id: string, wavPath: string): Promise<LibraryState> {
  await runCarma(["sound", "set", id, "--file", wavPath]);
  return loadLibrary();
}
