export type Section = "beat" | "pad" | "bass";
export type Mode = "design" | "chain";
export type BeatRowId = "kick" | "snare" | "hat" | "perc";

export interface BeatPattern {
  id: string;
  label: string;
  name: string;
  steps: Record<BeatRowId, number[]>;
}

export interface PadPattern {
  id: string;
  label: string;
  name: string;
  pads: number[];
}

export interface BassTake {
  id: string;
  label: string;
  name: string;
  waveform: string;
}

export interface ChainState {
  beat: string[];
  pad: string[];
  bass: string[];
}

export interface Fixtures {
  beats: BeatPattern[];
  pads: PadPattern[];
  bassTakes: BassTake[];
  chain: ChainState;
}

export const BEAT_ROWS: { id: BeatRowId; label: string }[] = [
  { id: "kick", label: "Kick" },
  { id: "snare", label: "Snare" },
  { id: "hat", label: "Hat" },
  { id: "perc", label: "Perc" },
];

export const CHAIN_BARS = 8;
export const STEPS_PER_BAR = 16;
export const TICK_MS = 125;

const WAVE_1 =
  "M0 52 L18 34 L30 58 L45 28 L62 54 L78 32 L94 60 L110 26 L128 48 L145 36 L162 62 L180 30 L196 52 L214 38 L230 58 L248 24 L264 50 L282 34 L300 58 L318 30 L336 54 L352 36 L370 60 L386 32 L400 46";
const WAVE_2 =
  "M0 40 L22 40 L36 60 L52 22 L70 58 L88 26 L104 62 L122 30 L140 54 L158 28 L176 62 L194 34 L212 56 L230 24 L248 58 L266 36 L284 60 L302 28 L320 52 L338 34 L356 62 L374 30 L400 42";
const WAVE_3 =
  "M0 48 L16 30 L34 56 L52 34 L70 62 L88 28 L106 50 L124 38 L142 60 L160 26 L178 54 L196 32 L214 58 L232 36 L250 62 L268 30 L286 52 L304 38 L322 60 L340 26 L358 54 L376 34 L400 50";

export function createInitialFixtures(): Fixtures {
  return {
    beats: [
      {
        id: "beat-a",
        label: "A",
        name: "groove",
        steps: { kick: [0, 4, 8, 12], snare: [4, 12], hat: [0, 2, 4, 6, 8, 10, 12, 14], perc: [6, 14] },
      },
      {
        id: "beat-b",
        label: "B",
        name: "half-time",
        steps: { kick: [0, 8], snare: [8, 15], hat: [1, 3, 5, 7, 9, 11, 13, 15], perc: [10, 12] },
      },
      {
        id: "beat-c",
        label: "C",
        name: "fill",
        steps: { kick: [0, 4, 8, 12], snare: [4, 10, 12, 14], hat: [0, 3, 6, 9, 12, 15], perc: [8, 10, 11, 12, 13, 14, 15] },
      },
    ],
    pads: [
      { id: "pad-a", label: "A", name: "Am to F", pads: [0, 1, 4, 5, 10] },
      { id: "pad-b", label: "B", name: "Dm to G", pads: [2, 3, 6, 7, 9, 14] },
      { id: "pad-c", label: "C", name: "drone", pads: [1, 4, 8, 11, 13, 15] },
    ],
    bassTakes: [
      { id: "bass-1", label: "T1", name: "Take 1", waveform: WAVE_1 },
      { id: "bass-2", label: "T2", name: "Take 2", waveform: WAVE_2 },
      { id: "bass-3", label: "T3", name: "Take 3", waveform: WAVE_3 },
    ],
    chain: {
      beat: ["beat-a", "beat-a", "beat-b", "beat-a", "beat-a", "beat-c", "beat-a", "beat-a"],
      pad: ["pad-a", "pad-a", "pad-a", "pad-a", "pad-b", "pad-b", "pad-b", "pad-b"],
      bass: ["bass-1", "bass-1", "bass-1", "bass-2", "bass-2", "bass-2", "bass-2", "bass-2"],
    },
  };
}

export function itemLabel(fixtures: Fixtures, section: Section, id: string): string {
  const list = section === "beat" ? fixtures.beats : section === "pad" ? fixtures.pads : fixtures.bassTakes;
  return list.find((item) => item.id === id)?.label ?? "?";
}

export function nextBeatLabel(items: { label: string }[]): string {
  return String.fromCharCode(65 + items.length);
}
