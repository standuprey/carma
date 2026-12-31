import {
  LIBRARY_AUDIO_WAVES,
  importLibraryAudio,
  type LibraryAudio,
  type LibraryState,
} from "./library";
import { nextPluginSlotName } from "./soundbank";

export const DEFAULT_REC_PLUGIN_SLOTS = ["plugin1", "plugin2", "plugin3"] as const;

export interface RecChopRegion {
  id: string;
  start: number;
  end: number;
  selected: boolean;
}

export interface RecAudio {
  libraryId: string | null;
  name: string;
  waveform: string;
  duration: string;
  durationSeconds: number;
  recording: boolean;
  chopping: boolean;
  regions: RecChopRegion[];
  pluginSlots: string[];
  pendingPrompt: string | null;
}

export interface RecState {
  audio: RecAudio | null;
  saved: boolean;
  history: RecAudio[];
}

export function createInitialRecState(): RecState {
  return { audio: null, saved: false, history: [] };
}

function durationSeconds(duration: string): number {
  const match = /^(\d+):(\d+(?:\.\d+)?)$/.exec(duration.trim());
  if (!match) return 12;
  return Number(match[1]) * 60 + Number(match[2]);
}

export function recAudioFromLibraryAudio(audio: LibraryAudio): RecAudio {
  return {
    libraryId: audio.id,
    name: audio.name,
    waveform: audio.waveform,
    duration: audio.duration,
    durationSeconds: durationSeconds(audio.duration),
    recording: false,
    chopping: false,
    regions: [],
    pluginSlots: [...DEFAULT_REC_PLUGIN_SLOTS],
    pendingPrompt: null,
  };
}

function withAudio(rec: RecState, audio: RecAudio, saved = false): RecState {
  return {
    audio,
    saved,
    history: rec.audio ? [...rec.history, rec.audio] : rec.history,
  };
}

export function renameRecAudio(rec: RecState, name: string): RecState {
  if (!rec.audio || rec.audio.name === name) return rec;
  return withAudio(rec, { ...rec.audio, name });
}

function nextCopyName(library: LibraryState, base: string): string {
  const names = new Set(library.audios.audios.map((audio) => audio.name));
  let candidate = `${base} copy`;
  let suffix = 2;
  while (names.has(candidate)) {
    candidate = `${base} copy ${suffix}`;
    suffix += 1;
  }
  return candidate;
}

export function duplicateRecAudio(rec: RecState, library: LibraryState): RecState {
  if (!rec.audio) return rec;
  const copy: RecAudio = {
    ...rec.audio,
    libraryId: null,
    name: nextCopyName(library, rec.audio.name),
    recording: false,
    chopping: false,
    regions: [],
    pluginSlots: [...DEFAULT_REC_PLUGIN_SLOTS],
    pendingPrompt: null,
  };
  return withAudio(rec, copy);
}

function uniqueId(name: string, existing: Set<string>, fallback: string): string {
  const stem =
    name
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

export function saveRecAudio(
  rec: RecState,
  library: LibraryState,
): { rec: RecState; library: LibraryState } {
  if (!rec.audio) return { rec, library };
  const audio = rec.audio;
  if (audio.libraryId && library.audios.audios.some((item) => item.id === audio.libraryId)) {
    const updatedLibrary: LibraryState = {
      ...library,
      audios: {
        ...library.audios,
        audios: library.audios.audios.map((item) =>
          item.id === audio.libraryId
            ? { ...item, name: audio.name, waveform: audio.waveform, duration: audio.duration }
            : item,
        ),
      },
    };
    return { rec: { ...rec, saved: true }, library: updatedLibrary };
  }

  const ids = new Set(library.audios.audios.map((item) => item.id));
  const id = uniqueId(audio.name, ids, "audio");
  const stored: LibraryAudio = {
    id,
    name: audio.name,
    media: `${library.audios.mediaDir}/${id}.wav`,
    waveform: audio.waveform,
    duration: audio.duration,
    tags: ["rec"],
  };
  return {
    rec: { ...rec, audio: { ...audio, libraryId: id }, saved: true },
    library: {
      ...library,
      audios: { ...library.audios, audios: [...library.audios.audios, stored] },
    },
  };
}

export function undoRecAudio(rec: RecState): RecState {
  if (!rec.audio || rec.history.length === 0) return rec;
  const history = rec.history.slice(0, -1);
  return { ...rec, audio: rec.history[rec.history.length - 1], history, saved: false };
}

function nextRecName(library: LibraryState): string {
  const names = new Set(library.audios.audios.map((audio) => audio.name));
  let index = 1;
  while (names.has(`Rec ${index}`)) index += 1;
  return `Rec ${index}`;
}

function recordedAudio(name: string): RecAudio {
  return {
    libraryId: null,
    name,
    waveform: LIBRARY_AUDIO_WAVES[0],
    duration: "0:04",
    durationSeconds: 4,
    recording: true,
    chopping: false,
    regions: [],
    pluginSlots: [...DEFAULT_REC_PLUGIN_SLOTS],
    pendingPrompt: null,
  };
}

export function toggleRecRecording(rec: RecState, library: LibraryState): RecState {
  if (rec.audio?.recording) {
    return { ...rec, audio: { ...rec.audio, recording: false } };
  }
  return withAudio(rec, recordedAudio(nextRecName(library)));
}

export function importRecAudio(
  rec: RecState,
  library: LibraryState,
  fileName: string,
): { rec: RecState; library: LibraryState } {
  const result = importLibraryAudio(library, fileName);
  const imported = result.library.audios.audios.find((audio) => audio.id === result.id);
  if (!imported) return { rec, library };
  return {
    rec: { ...rec, audio: recAudioFromLibraryAudio(imported), saved: true, history: [] },
    library: result.library,
  };
}

export function formatRecTime(seconds: number): string {
  const safe = Math.max(0, seconds);
  const minutes = Math.floor(safe / 60);
  const rest = safe - minutes * 60;
  return `${minutes}:${rest.toFixed(1).padStart(4, "0")}`;
}

export function parseRecTime(value: string): number | null {
  const trimmed = value.trim();
  if (/^\d+(?:\.\d+)?$/.test(trimmed)) return Number(trimmed);
  const match = /^(\d+):(\d{1,2}(?:\.\d+)?)$/.exec(trimmed);
  if (!match) return null;
  return Number(match[1]) * 60 + Number(match[2]);
}

interface WavePoint {
  x: number;
  y: number;
}

function waveformPoints(waveform: string): WavePoint[] {
  const numbers = (waveform.match(/-?\d+(?:\.\d+)?/g) ?? []).map(Number);
  const points: WavePoint[] = [];
  for (let index = 0; index + 1 < numbers.length; index += 2) {
    points.push({ x: numbers[index], y: numbers[index + 1] });
  }
  return points;
}

export function proposeChopRegions(waveform: string, totalSeconds: number): RecChopRegion[] {
  const duration = totalSeconds > 0 ? totalSeconds : 12;
  const points = waveformPoints(waveform);
  const round = (value: number) => Math.round(value * 10) / 10;
  const fallback = () => {
    const cuts = [round(duration / 3), round((duration * 2) / 3)];
    return [
      { id: "region-1", start: 0, end: cuts[0], selected: true },
      { id: "region-2", start: cuts[0], end: cuts[1], selected: true },
      { id: "region-3", start: cuts[1], end: round(duration), selected: false },
    ];
  };
  if (points.length < 6) return fallback();

  const maxX = points[points.length - 1].x || 1;
  const ys = points.map((point) => point.y);
  const center = (Math.min(...ys) + Math.max(...ys)) / 2;
  const amplitudes = points.map((point) => Math.abs(point.y - center));
  const window = Math.max(1, Math.floor(points.length * 0.12));

  const cutIndex = (target: number, minimum: number) => {
    let best = Math.min(points.length - 2, Math.max(minimum, target));
    let bestAmplitude = Number.POSITIVE_INFINITY;
    const from = Math.max(minimum, target - window);
    const to = Math.min(points.length - 2, target + window);
    for (let index = from; index <= to; index += 1) {
      if (amplitudes[index] < bestAmplitude) {
        bestAmplitude = amplitudes[index];
        best = index;
      }
    }
    return best;
  };

  const first = cutIndex(Math.floor(points.length / 3), 1);
  const second = cutIndex(Math.floor((points.length * 2) / 3), first + 1);
  const toSeconds = (index: number) => round((points[index].x / maxX) * duration);
  const firstEnd = Math.max(0.1, Math.min(duration - 0.1, toSeconds(first)));
  const secondEnd = Math.max(firstEnd + 0.1, Math.min(duration - 0.1, toSeconds(second)));
  if (secondEnd >= duration) return fallback();
  return [
    { id: "region-1", start: 0, end: firstEnd, selected: true },
    { id: "region-2", start: firstEnd, end: secondEnd, selected: true },
    { id: "region-3", start: secondEnd, end: round(duration), selected: false },
  ];
}

export function enterRecChop(rec: RecState): RecState {
  if (!rec.audio) return rec;
  const regions =
    rec.audio.regions.length > 0
      ? rec.audio.regions
      : proposeChopRegions(rec.audio.waveform, rec.audio.durationSeconds);
  return { ...rec, audio: { ...rec.audio, chopping: true, regions } };
}

export function cancelRecChop(rec: RecState): RecState {
  if (!rec.audio) return rec;
  return { ...rec, audio: { ...rec.audio, chopping: false } };
}

export function addRecRegion(rec: RecState, at?: number): RecState {
  if (!rec.audio) return rec;
  const regions = rec.audio.regions;
  const duration = rec.audio.durationSeconds > 0 ? rec.audio.durationSeconds : 12;
  const round = (value: number) => Math.round(value * 10) / 10;
  const used = new Set(regions.map((region) => region.id));
  let index = regions.length + 1;
  while (used.has(`region-${index}`)) index += 1;
  const id = `region-${index}`;

  if (at === undefined) {
    if (regions.length === 0) {
      const end = Math.min(duration, 1);
      return {
        ...rec,
        audio: {
          ...rec.audio,
          chopping: true,
          regions: [{ id, start: 0, end: round(Math.max(0.1, end)), selected: true }],
        },
      };
    }
    const candidates = regions.filter((region) => region.end - region.start > 0.2);
    const selected = candidates.filter((region) => region.selected);
    const pool = selected.length > 0 ? selected : candidates.length > 0 ? candidates : regions;
    const target = [...pool].sort((left, right) => right.end - right.start - (left.end - left.start))[0];
    const mid = round(target.start + (target.end - target.start) / 2);
    if (mid > target.start + 0.05 && mid < target.end - 0.05) {
      return {
        ...rec,
        audio: {
          ...rec.audio,
          chopping: true,
          regions: [
            ...regions.map((region) => (region.id === target.id ? { ...region, end: mid } : region)),
            { id, start: mid, end: target.end, selected: true },
          ],
        },
      };
    }
  }

  const maxEnd = regions.length > 0 ? Math.max(...regions.map((region) => region.end)) : 0;
  const rawStart = at !== undefined ? at : maxEnd;
  const start = Math.min(Math.max(0, round(rawStart)), Math.max(0, duration - 0.1));
  const end = Math.min(duration, round(start + Math.max(0.2, Math.min(2, duration * 0.1))));
  const region: RecChopRegion = {
    id,
    start,
    end: Math.max(round(start + 0.1), end),
    selected: true,
  };
  return {
    ...rec,
    audio: { ...rec.audio, chopping: true, regions: [...regions, region] },
  };
}

export function updateRecRegion(
  rec: RecState,
  id: string,
  patch: Partial<Pick<RecChopRegion, "start" | "end" | "selected">>,
): RecState {
  if (!rec.audio) return rec;
  const duration = rec.audio.durationSeconds;
  return {
    ...rec,
    audio: {
      ...rec.audio,
      regions: rec.audio.regions.map((region) => {
        if (region.id !== id) return region;
        let start = patch.start ?? region.start;
        let end = patch.end ?? region.end;
        start = Math.max(0, Math.min(duration, start));
        end = Math.max(0, Math.min(duration, end));
        if (end <= start) {
          if (patch.start !== undefined) start = Math.max(0, end - 0.1);
          else end = Math.min(duration, start + 0.1);
        }
        return { ...region, start, end, selected: patch.selected ?? region.selected };
      }),
    },
  };
}

export function removeRecRegion(rec: RecState, id: string): RecState {
  if (!rec.audio) return rec;
  return {
    ...rec,
    audio: { ...rec.audio, regions: rec.audio.regions.filter((region) => region.id !== id) },
  };
}

function uniqueSoundName(name: string, names: Set<string>): string {
  if (!names.has(name)) return name;
  let suffix = 2;
  while (names.has(`${name} ${suffix}`)) suffix += 1;
  return `${name} ${suffix}`;
}

export function saveRecChops(
  rec: RecState,
  library: LibraryState,
): { rec: RecState; library: LibraryState; soundIds: string[] } {
  if (!rec.audio) return { rec, library, soundIds: [] };
  const selected = rec.audio.regions.filter((region) => region.selected && region.end > region.start);
  if (selected.length === 0) return { rec, library, soundIds: [] };

  const usedIds = new Set(library.sounds.sounds.map((sound) => sound.id));
  const usedNames = new Set(library.sounds.sounds.map((sound) => sound.name));
  const newSounds = selected.map((_, index) => {
    const baseName = `${rec.audio?.name ?? "Audio"} chop ${index + 1}`;
    const name = uniqueSoundName(baseName, usedNames);
    usedNames.add(name);
    const id = uniqueId(name, usedIds, "sound");
    usedIds.add(id);
    return {
      id,
      name,
      media: `${library.sounds.mediaDir}/${id}.wav`,
      waveform: rec.audio?.waveform ?? LIBRARY_AUDIO_WAVES[0],
      tags: ["chop"],
    };
  });
  const soundIds = newSounds.map((sound) => sound.id);
  return {
    rec: { ...rec, audio: { ...rec.audio, chopping: false } },
    library: {
      ...library,
      sounds: { ...library.sounds, sounds: [...library.sounds.sounds, ...newSounds] },
    },
    soundIds,
  };
}

export function addRecPluginSlot(rec: RecState): RecState {
  if (!rec.audio) return rec;
  const updated: RecAudio = {
    ...rec.audio,
    pluginSlots: [...rec.audio.pluginSlots, nextPluginSlotName(rec.audio.pluginSlots)],
  };
  return withAudio(rec, updated);
}

export function removeRecPluginSlot(rec: RecState, slot: string): RecState {
  if (!rec.audio || !rec.audio.pluginSlots.includes(slot)) return rec;
  const updated: RecAudio = {
    ...rec.audio,
    pluginSlots: rec.audio.pluginSlots.filter((name) => name !== slot),
  };
  return withAudio(rec, updated);
}

export function submitRecPrompt(rec: RecState, prompt: string): RecState {
  if (!rec.audio) return rec;
  const trimmed = prompt.trim();
  if (!trimmed) return rec;
  return { ...rec, audio: { ...rec.audio, pendingPrompt: trimmed } };
}

