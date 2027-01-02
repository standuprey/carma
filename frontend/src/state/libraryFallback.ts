// Deterministic in-memory library backend for the browser/Vitest fallback.
// Nothing is written to disk; every command returns the same shape as the CLI.
import { registerFallback } from "../platform";

export interface FallbackAudioSeed {
  id: string;
  name: string;
  path?: string;
  sample_rate?: number;
  channels?: number;
  frames?: number;
  waveform?: string;
  duration?: string;
  durationSeconds?: number;
}

export interface FallbackSoundSeed {
  id: string;
  name: string;
  path?: string;
  gain?: number;
  note?: number;
  sample_rate?: number;
  channels?: number;
  frames?: number;
  waveform?: string;
  duration?: string;
  durationSeconds?: number;
}

export interface FallbackBankKey {
  key: number;
  sound: string;
  gain?: number;
}

export interface FallbackBankSeed {
  id: string;
  name: string;
  type: "drum" | "pad";
  color?: string;
  keys?: FallbackBankKey[];
  plugins?: unknown[];
}

export interface LibraryFallbackSeed {
  audios?: FallbackAudioSeed[];
  sounds?: FallbackSoundSeed[];
  soundbanks?: FallbackBankSeed[];
}

interface AudioRecord extends FallbackAudioSeed {
  path: string;
  sample_rate: number;
  channels: number;
  frames: number;
  waveform: string;
  duration: string;
  durationSeconds: number;
}

interface SoundRecord extends FallbackSoundSeed {
  path: string;
  gain: number;
  sample_rate: number;
  channels: number;
  frames: number;
  waveform: string;
  duration: string;
  durationSeconds: number;
}

interface BankRecord {
  id: string;
  name: string;
  type: "drum" | "pad";
  color: string;
  keys: { key: number; sound: string; gain: number }[];
  plugins: unknown[];
}

interface CatalogState {
  audios: AudioRecord[];
  sounds: SoundRecord[];
  soundbanks: BankRecord[];
}

let state: CatalogState = { audios: [], sounds: [], soundbanks: [] };

function formatDuration(seconds: number): string {
  const total = Math.max(0, Math.round(seconds));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

function parseDuration(label: string): number {
  const match = /^(\d+):(\d+(?:\.\d+)?)$/.exec(label);
  return match ? Number(match[1]) * 60 + Number(match[2]) : 0;
}

function hashText(text: string): number {
  let hash = 2166136261;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return Math.abs(hash);
}

function deterministicWaveform(seed: string): string {
  const hash = hashText(seed);
  const points: string[] = [];
  for (let index = 0; index <= 120; index += 6) {
    const wobble = ((hash >> (index % 24)) & 0xff) / 255;
    const amplitude = 2 + wobble * 16;
    const y = index % 12 === 0 ? 12 + amplitude / 2 : 12 - amplitude / 2;
    points.push(`${points.length === 0 ? "M" : "L"}${index} ${Math.round(y * 100) / 100}`);
  }
  return points.join(" ");
}

function slugify(name: string): string {
  return (
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "item"
  );
}

function dedupId(base: string, existing: string[]): string {
  if (!existing.includes(base)) return base;
  let suffix = 1;
  while (existing.includes(`${base}-${suffix}`)) suffix += 1;
  return `${base}-${suffix}`;
}

function fileName(file: string): string {
  return file.split(/[\\/]/).pop() || file;
}

function rejectCorrupt(file: string, prefix: string): never {
  const name = fileName(file);
  if (/corrupt/i.test(name) || !/\.(wav|mp3|flac|ogg|aiff)$/i.test(name)) {
    throw new Error(`${prefix}: cannot import ${file}: unsupported or corrupt audio format`);
  }
  throw new Error(`${prefix}: cannot import ${file}: invalid audio`);
}

function normalizeAudio(seed: FallbackAudioSeed): AudioRecord {
  const sampleRate = seed.sample_rate ?? 48000;
  const channels = seed.channels ?? 2;
  const frames = seed.frames ?? 96000;
  const durationSeconds = seed.durationSeconds ?? frames / sampleRate;
  const duration = seed.duration ?? formatDuration(durationSeconds);
  return {
    ...seed,
    path: seed.path ?? `${seed.id}.wav`,
    sample_rate: sampleRate,
    channels,
    frames,
    waveform: seed.waveform ?? deterministicWaveform(seed.id),
    duration,
    durationSeconds: seed.duration ? parseDuration(seed.duration) : durationSeconds,
  };
}

function normalizeSound(seed: FallbackSoundSeed): SoundRecord {
  const sampleRate = seed.sample_rate ?? 48000;
  const channels = seed.channels ?? 2;
  const frames = seed.frames ?? 48000;
  const durationSeconds = seed.durationSeconds ?? frames / sampleRate;
  const duration = seed.duration ?? formatDuration(durationSeconds);
  return {
    ...seed,
    path: seed.path ?? `${seed.id}.wav`,
    gain: seed.gain ?? 1,
    sample_rate: sampleRate,
    channels,
    frames,
    waveform: seed.waveform ?? deterministicWaveform(seed.id),
    duration,
    durationSeconds: seed.duration ? parseDuration(seed.duration) : durationSeconds,
  };
}

export function resetLibraryFallback(seed: LibraryFallbackSeed = {}): void {
  state = {
    audios: (seed.audios ?? []).map(normalizeAudio),
    sounds: (seed.sounds ?? []).map(normalizeSound),
    soundbanks: (seed.soundbanks ?? []).map((bank) => ({
      id: bank.id,
      name: bank.name,
      type: bank.type,
      color: bank.color ?? "#6aa7e8",
      keys: (bank.keys ?? []).map((key) => ({ key: key.key, sound: key.sound, gain: key.gain ?? 1 })),
      plugins: bank.plugins ?? [],
    })),
  };
}

function audioPublic(entry: AudioRecord) {
  return {
    id: entry.id,
    name: entry.name,
    path: entry.path,
    sample_rate: entry.sample_rate,
    channels: entry.channels,
    frames: entry.frames,
  };
}

function soundPublic(entry: SoundRecord) {
  return {
    id: entry.id,
    name: entry.name,
    path: entry.path,
    gain: entry.gain,
    ...(entry.note === undefined ? {} : { note: entry.note }),
  };
}

function bankPublic(bank: BankRecord) {
  return {
    id: bank.id,
    name: bank.name,
    type: bank.type,
    color: bank.color,
    keys: bank.keys,
    plugins: bank.plugins,
  };
}

function option(args: string[], flag: string): string | undefined {
  const index = args.indexOf(flag);
  return index >= 0 ? args[index + 1] : undefined;
}

function fallbackWaveInfo(path: string) {
  const file = fileName(path);
  const audio = state.audios.find((entry) => entry.path === file);
  if (audio) {
    return {
      waveform: audio.waveform,
      duration: audio.duration,
      durationSeconds: audio.durationSeconds,
      frames: audio.frames,
      sampleRate: audio.sample_rate,
      channels: audio.channels,
    };
  }
  const sound = state.sounds.find((entry) => entry.path === file);
  if (sound) {
    return {
      waveform: sound.waveform,
      duration: sound.duration,
      durationSeconds: sound.durationSeconds,
      frames: sound.frames,
      sampleRate: sound.sample_rate,
      channels: sound.channels,
    };
  }
  return {
    waveform: "M0 12 L120 12",
    duration: "0:00",
    durationSeconds: 0,
    frames: 0,
    sampleRate: 48000,
    channels: 2,
  };
}

function addAudio(args: string[]) {
  const name = args[2];
  const file = args[3];
  if (!name || !file) rejectCorrupt(file ?? "", "audio add failed");
  if (/corrupt/i.test(fileName(file)) || !/\.(wav|mp3|flac|ogg|aiff)$/i.test(fileName(file))) {
    return rejectCorrupt(file, "audio add failed");
  }
  const id = dedupId(slugify(name), state.audios.map((entry) => entry.id));
  const frames = 48000 + (hashText(file) % 48000);
  const record = normalizeAudio({ id, name, path: `${fileName(file)}`, frames });
  state.audios.push(record);
  return audioPublic(record);
}

function addSound(args: string[]) {
  const name = args[2];
  const file = args[3];
  if (!name || !file) rejectCorrupt(file ?? "", "sound add failed");
  if (/corrupt/i.test(fileName(file)) || !/\.(wav|mp3|flac|ogg|aiff)$/i.test(fileName(file))) {
    return rejectCorrupt(file, "sound add failed");
  }
  const id = dedupId(slugify(name), state.sounds.map((entry) => entry.id));
  const note = option(args, "--note");
  const gain = option(args, "--gain");
  const frames = 24000 + (hashText(file) % 24000);
  const record = normalizeSound({
    id,
    name,
    path: fileName(file),
    frames,
    ...(note ? { note: Number(note) } : {}),
    ...(gain ? { gain: Number(gain) } : {}),
  });
  state.sounds.push(record);
  return soundPublic(record);
}

function setAudio(args: string[]) {
  const id = args[2];
  const entry = state.audios.find((item) => item.id === id);
  if (!entry) throw new Error(`audio set failed: audios: unknown audio id ${id}`);
  const name = option(args, "--name");
  const file = option(args, "--file");
  if (name !== undefined) entry.name = name;
  if (file !== undefined) {
    if (/corrupt/i.test(fileName(file)) || !/\.(wav|mp3|flac|ogg|aiff)$/i.test(fileName(file))) {
      rejectCorrupt(file, "audio set failed");
    }
    entry.frames = 48000 + (hashText(file) % 48000);
    entry.durationSeconds = entry.frames / entry.sample_rate;
    entry.duration = formatDuration(entry.durationSeconds);
    entry.waveform = deterministicWaveform(`${entry.id}:${file}`);
  }
  return audioPublic(entry);
}

function setSound(args: string[]) {
  const id = args[2];
  const entry = state.sounds.find((item) => item.id === id);
  if (!entry) throw new Error(`sound set failed: sounds: unknown sound id ${id}`);
  const name = option(args, "--name");
  const file = option(args, "--file");
  const gain = option(args, "--gain");
  const note = option(args, "--note");
  if (name !== undefined) entry.name = name;
  if (gain !== undefined) entry.gain = Number(gain);
  if (args.includes("--clear-note")) delete entry.note;
  if (note !== undefined) entry.note = Number(note);
  if (file !== undefined) {
    if (/corrupt/i.test(fileName(file)) || !/\.(wav|mp3|flac|ogg|aiff)$/i.test(fileName(file))) {
      rejectCorrupt(file, "sound set failed");
    }
    entry.frames = 24000 + (hashText(file) % 24000);
    entry.durationSeconds = entry.frames / entry.sample_rate;
    entry.duration = formatDuration(entry.durationSeconds);
    entry.waveform = deterministicWaveform(`${entry.id}:${file}`);
  }
  return soundPublic(entry);
}

function removeSound(args: string[]) {
  const id = args[2];
  const index = state.sounds.findIndex((entry) => entry.id === id);
  if (index < 0) throw new Error(`sound remove failed: sounds: unknown sound id ${id}`);
  state.sounds.splice(index, 1);
  const pruned: { bank: string; keys: number[] }[] = [];
  for (const bank of state.soundbanks) {
    const keys = bank.keys.filter((key) => key.sound === id).map((key) => key.key);
    if (keys.length > 0) {
      bank.keys = bank.keys.filter((key) => key.sound !== id);
      pruned.push({ bank: bank.id, keys });
    }
  }
  return { removed: id, pruned };
}

function handleCli(args: string[]) {
  const [group, sub] = args;
  if (group === "audio") {
    if (sub === "list") return { audios: state.audios.map(audioPublic) };
    if (sub === "add") return addAudio(args);
    if (sub === "set") return setAudio(args);
    if (sub === "show") {
      const entry = state.audios.find((item) => item.id === args[2]);
      if (!entry) throw new Error(`audio show failed: audios: unknown audio id ${args[2]}`);
      return audioPublic(entry);
    }
    if (sub === "remove") {
      const id = args[2];
      const index = state.audios.findIndex((entry) => entry.id === id);
      if (index < 0) throw new Error(`audio remove failed: audios: unknown audio id ${id}`);
      state.audios.splice(index, 1);
      return { removed: id };
    }
  }
  if (group === "sound") {
    if (sub === "list") return { sounds: state.sounds.map(soundPublic) };
    if (sub === "add") return addSound(args);
    if (sub === "set") return setSound(args);
    if (sub === "show") {
      const entry = state.sounds.find((item) => item.id === args[2]);
      if (!entry) throw new Error(`sound show failed: sounds: unknown sound id ${args[2]}`);
      return soundPublic(entry);
    }
    if (sub === "remove") return removeSound(args);
  }
  if (group === "soundbank") {
    if (sub === "list") return { soundbanks: state.soundbanks.map(bankPublic) };
    if (sub === "set") {
      const bank = state.soundbanks.find((item) => item.id === args[2]);
      if (!bank) throw new Error(`soundbank set failed: soundbanks: unknown soundbank id ${args[2]}`);
      const name = option(args, "--name");
      const color = option(args, "--color");
      const type = option(args, "--type");
      if (name !== undefined) bank.name = name;
      if (color !== undefined) bank.color = color;
      if (type === "drum" || type === "pad") bank.type = type;
      return bankPublic(bank);
    }
    if (sub === "remove") {
      const id = args[2];
      const index = state.soundbanks.findIndex((entry) => entry.id === id);
      if (index < 0) throw new Error(`soundbank remove failed: soundbanks: unknown soundbank id ${id}`);
      state.soundbanks.splice(index, 1);
      return { removed: id };
    }
  }
  throw new Error(`carma ${args.join(" ")} failed: unsupported command`);
}

export function registerLibraryFallback(): void {
  registerFallback("carma_cli", (args) => handleCli((args?.args as string[]) ?? []));
  registerFallback("library_media_path", (args) => {
    const kind = String(args?.kind ?? "");
    const file = String(args?.file ?? "");
    return `/fallback/lib/${kind}/${file}`;
  });
  registerFallback("wav_info", (args) => fallbackWaveInfo(String(args?.path ?? "")));
  registerFallback("daemon_request", () => {
    throw new Error("no daemon is running in the browser fallback");
  });
}
