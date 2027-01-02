import { resetLibraryFallback } from "../state/libraryFallback";

const WAVE_1 =
  "M0 12 L8 6 L15 17 L23 4 L31 18 L39 8 L47 16 L55 5 L63 19 L71 9 L79 15 L87 4 L95 18 L103 8 L111 16 L120 11";
const WAVE_2 =
  "M0 14 L10 10 L20 16 L30 8 L40 18 L50 11 L60 15 L70 7 L80 17 L90 12 L100 16 L110 9 L120 13";
const WAVE_3 =
  "M0 12 L6 12 L10 4 L16 20 L22 12 L30 12 L34 6 L40 18 L46 12 L60 12 L66 8 L72 16 L78 12 L120 12";
const WAVE_4 =
  "M0 9 L9 14 L18 7 L27 17 L36 10 L45 15 L54 6 L63 18 L72 11 L81 16 L90 8 L99 15 L108 10 L120 12";

export function seedLibraryFallback(): void {
  resetLibraryFallback({
    audios: [
      { id: "rain-loop", name: "Rain Loop", waveform: WAVE_4, duration: "0:30", frames: 1_440_000 },
      { id: "vocal-hum", name: "Vocal Hum", waveform: WAVE_1, duration: "0:09", frames: 432_000 },
      { id: "drum-bus", name: "Drum Bus", waveform: WAVE_2, duration: "0:14", frames: 672_000 },
      { id: "guitar-sketch", name: "Guitar Sketch", waveform: WAVE_3, duration: "0:11", frames: 528_000 },
    ],
    sounds: [
      { id: "rust-kick", name: "Rust Kick", waveform: WAVE_3, duration: "0:02", frames: 96_000 },
      { id: "rust-snare", name: "Rust Snare", waveform: WAVE_4, duration: "0:02", frames: 96_000 },
      { id: "rust-hat", name: "Rust Hat", waveform: WAVE_1, duration: "0:01", frames: 48_000 },
      { id: "glass-bell", name: "Glass Bell", waveform: WAVE_2, duration: "0:04", frames: 192_000 },
      { id: "moss-chord", name: "Moss Chord", waveform: WAVE_1, duration: "0:03", frames: 144_000 },
      { id: "ember-drone", name: "Ember Drone", waveform: WAVE_2, duration: "0:06", frames: 288_000 },
      { id: "field-snare", name: "Field Snare", waveform: WAVE_3, duration: "0:02", frames: 96_000 },
    ],
    soundbanks: [
      { id: "rust-kit", name: "Rust Kit", type: "drum", color: "#e07a5f", keys: ["rust-kick", "rust-snare", "rust-hat"].map((sound, index) => ({ key: 36 + index, sound })) },
      { id: "glass-kit", name: "Glass Kit", type: "drum", color: "#9b8ce8", keys: ["glass-bell", "ember-drone"].map((sound, index) => ({ key: 36 + index, sound })) },
      { id: "deep-kit", name: "Deep Kit", type: "drum", color: "#4fb8a6", keys: ["moss-chord", "ember-drone"].map((sound, index) => ({ key: 36 + index, sound })) },
      { id: "break-kit", name: "Break Kit", type: "drum", color: "#6aa7e8", keys: ["rust-snare", "rust-hat", "rust-kick"].map((sound, index) => ({ key: 36 + index, sound })) },
      { id: "moss-pad", name: "Moss Pad", type: "pad", color: "#9fbfa9", keys: [{ key: 60, sound: "moss-chord" }] },
      { id: "ember-pad", name: "Ember Pad", type: "pad", color: "#e8b86a", keys: [{ key: 60, sound: "ember-drone" }] },
      { id: "night-pad", name: "Night Pad", type: "pad", color: "#8e8ea8", keys: [{ key: 60, sound: "glass-bell" }] },
      { id: "dust-pad", name: "Dust Pad", type: "pad", color: "#c9a87c", keys: [{ key: 60, sound: "moss-chord" }] },
    ],
  });
}
