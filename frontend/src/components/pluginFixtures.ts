export interface PluginComponent {
  id: string;
  label: string;
  kind: "knob" | "selector" | "monitor";
  x: number;
  y: number;
  w: number;
  h: number;
  defaultValue?: number;
  options?: string[];
}

export interface DiscussionMessage {
  role: "user" | "assistant";
  content: string;
}

export interface PluginFixture {
  id: string;
  name: string;
  components: PluginComponent[];
  discussion: DiscussionMessage[];
}

export const PLUGIN_FIXTURES: Record<string, PluginFixture> = {
  plugin1: {
    id: "tape-saturation",
    name: "Tape Saturation",
    components: [
      { id: "drive", label: "Drive", kind: "knob", x: 0, y: 0, w: 1, h: 1, defaultValue: 0.45 },
      { id: "tone", label: "Tone", kind: "selector", x: 1, y: 0, w: 1, h: 1, options: ["Warm", "Bright"], defaultValue: 0 },
      { id: "mix", label: "Mix", kind: "knob", x: 2, y: 0, w: 1, h: 1, defaultValue: 0.7 },
      { id: "output", label: "Output", kind: "monitor", x: 0, y: 1, w: 5, h: 3 },
    ],
    discussion: [
      { role: "user", content: "Make a warm tape saturation with drive, tone and mix." },
      {
        role: "assistant",
        content: "Built Tape Saturation with Drive, Tone and Mix controls. Drive adds soft saturation, Tone rolls off highs, and Mix blends the processed signal.",
      },
    ],
  },
  plugin2: {
    id: "room-reverb",
    name: "Room Reverb",
    components: [
      { id: "size", label: "Size", kind: "knob", x: 0, y: 0, w: 1, h: 1, defaultValue: 0.5 },
      { id: "decay", label: "Decay", kind: "knob", x: 1, y: 0, w: 1, h: 1, defaultValue: 0.4 },
      { id: "mix", label: "Mix", kind: "knob", x: 2, y: 0, w: 1, h: 1, defaultValue: 0.35 },
      { id: "output", label: "Output", kind: "monitor", x: 0, y: 1, w: 5, h: 4 },
    ],
    discussion: [
      { role: "user", content: "Create a short room reverb with visible output metering." },
      {
        role: "assistant",
        content: "Built Room Reverb with Size, Decay and Mix knobs plus an Output monitor.",
      },
    ],
  },
  plugin3: {
    id: "soft-clip",
    name: "Soft Clip",
    components: [
      { id: "ceiling", label: "Ceiling", kind: "knob", x: 0, y: 0, w: 1, h: 1, defaultValue: 0.8 },
      { id: "mix", label: "Mix", kind: "knob", x: 1, y: 0, w: 1, h: 1, defaultValue: 1 },
      { id: "output", label: "Output", kind: "monitor", x: 0, y: 1, w: 5, h: 2 },
    ],
    discussion: [
      { role: "user", content: "Give me a gentle clipper to tame peaks." },
      {
        role: "assistant",
        content: "Built Soft Clip with a Ceiling knob and a Mix knob for parallel clipping.",
      },
    ],
  },
};

export function pluginForSlot(slot: string): PluginFixture | null {
  return PLUGIN_FIXTURES[slot] ?? null;
}
