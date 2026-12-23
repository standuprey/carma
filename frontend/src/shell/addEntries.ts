export interface AddEntry {
  name: string;
  tags: string[];
  wave?: string;
}

const WAVE_A = "M0 12 L8 6 L15 17 L23 4 L31 18 L39 8 L47 16 L55 5 L63 19 L71 9 L79 15 L87 4 L95 18 L103 8 L111 16 L120 11";
const WAVE_B = "M0 14 L10 10 L20 16 L30 8 L40 18 L50 11 L60 15 L70 7 L80 17 L90 12 L100 16 L110 9 L120 13";
const WAVE_C = "M0 12 L6 12 L10 4 L16 20 L22 12 L30 12 L34 6 L40 18 L46 12 L60 12 L66 8 L72 16 L78 12 L120 12";

export const ADD_ENTRIES: Record<"beat" | "pad", AddEntry[]> = {
  beat: [
    { name: "Dub kick loop", tags: ["drums", "dub"], wave: WAVE_A },
    { name: "Rain outside", tags: ["outdoor"], wave: WAVE_B },
    { name: "Door knock", tags: ["one-shot"], wave: WAVE_C },
  ],
  pad: [
    { name: "Am to F", tags: ["chords", "warm"] },
    { name: "Dm to G", tags: ["chords"] },
    { name: "Drone", tags: ["pad", "long"] },
  ],
};

export const ADD_TAGS: Record<"beat" | "pad", string[]> = {
  beat: ["drums", "dub", "loop"],
  pad: ["chords", "pad", "long"],
};

export function filterEntries(entries: AddEntry[], query: string, activeTags: string[]): AddEntry[] {
  const needle = query.trim().toLowerCase();
  return entries.filter((entry) => {
    const text = `${entry.name} ${entry.tags.join(" ")}`.toLowerCase();
    const matchesQuery = needle.length === 0 || text.includes(needle);
    const matchesTags = activeTags.every((tag) => entry.tags.includes(tag));
    return matchesQuery && matchesTags;
  });
}
