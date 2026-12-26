import type { Mode, Section } from "../state/fixtures";

export type PatternVariant = "beat" | "pad";

export type Command =
  | { type: "transport.togglePlay" }
  | { type: "mode.set"; mode: Mode }
  | { type: "select.prev"; section: Section }
  | { type: "select.next"; section: Section }
  | { type: "timeline.nextLength" }
  | { type: "rows.nextSize"; variant: PatternVariant }
  | { type: "pattern.save"; variant: PatternVariant }
  | { type: "pattern.reset"; variant: PatternVariant };
