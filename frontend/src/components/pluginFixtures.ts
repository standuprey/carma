export interface PluginComponent {
  label: string;
  kind: "knob" | "selector" | "monitor";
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
      { label: "Drive", kind: "knob" },
      { label: "Tone", kind: "selector" },
      { label: "Mix", kind: "knob" },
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
      { label: "Size", kind: "knob" },
      { label: "Decay", kind: "knob" },
      { label: "Mix", kind: "knob" },
      { label: "Output", kind: "monitor" },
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
      { label: "Ceiling", kind: "knob" },
      { label: "Mix", kind: "knob" },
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
