---
id: "00"
title: "tempo/meter map: click follows multiple tempo and meter changes over time"
kind: HITL
blocked_by: []
touches: [config, metronome, engine, cli]
verify: cli
unsafe_with: []
---

## Outcome

The metronome click follows the project's full `tempo[]` and `meter[]` maps
instead of only segment `[0]`: tempo **steps** at each change's `at.beats`
boundary (constant period per segment), the downbeat cadence changes when the
meter does, and a single-segment project behaves byte-for-byte as it does today.
`carma record`, the standalone `carma metronome`, count-off and the live `.`/`|`
indicator all follow the map. `carma metronome --bpm <n>` forces a constant
tempo, ignoring the map.

## Scope

- `config`: extend the typed reader (`metronome_config`) to surface the full
  sorted `tempo[]` and `meter[]` maps. Fail fast on an unsorted or
  duplicate-`at.beats` map (ambiguous is an error, not a silent pick).
- `metronome`: make `ClickLine` segment-aware. Beat `k`'s frame is the prefix
  sum of the periods of all beats before it; each segment's period is
  `SAMPLE_RATE × 60 / bpm`; a beat is a downbeat per the meter in effect at that
  beat (`numerator` only; `denominator` stays unused). A single entry in each
  map is the current constant-tempo behaviour.
- `engine`: build the line from the map in both `click_line_from_file` (record)
  and `plan_metronome` (standalone). Count-off pre-roll and the per-beat
  indicator use the map, falling back to the first segment for the pre-roll.
- `cli`: `--bpm <n>` becomes "audition this one tempo" — it forces a constant
  single-segment line, ignoring the map (the map's first numerator governs the
  meter unless it is also changed). No other CLI surface changes.
- Tests at each boundary: tempo stepping at a change beat, meter/downbeat
  relocation, unsorted/duplicate fail-fast, and single-segment parity with the
  pre-map behaviour.

## Out of scope

- `ticks_per_second` / `subdivisions_per_quarter_note`: still stored and unused.
- Ramped/interpolated tempo changes (step only, MIDI-style).
- Editing UI for the maps; `meter[]` `denominator` remains unused.
- The `interfaces::Metronome` trait: it is not on the playback path, so it is
  left unchanged by this slice.

## Done when

- `cargo test` green. New boundary tests prove: a tempo change steps the beat
  length exactly at the change beat; a meter change relocates the downbeat from
  its `at.beats`; an unsorted or duplicate-`at` map fails fast; and a
  single-segment project produces identical timing to the pre-map code.
- `carma metronome` and `carma record` play the map; `--bpm <n>` clicks at a
  steady tempo regardless of the map.

## Requirement confirmation

Confirmed 2026-12-03 by the owner (01a239b5-431a-749c-9e91-f1a37aa02693).

- **Step, not ramp**: tempo changes jump at `at.beats`; each segment has a
  constant period. No interpolation.
- **Meter effective at `at.beats`**: the meter in effect at a beat decides
  whether it is a downbeat; `denominator` is not used. Confirmed 2026-12-03:
  a meter change at beat `B` resets the downbeat grid to that beat — `B` is a
  downbeat, then every `numerator` beats after (`(k − B) % numerator == 0`), so
  the change actually redefines the grid instead of being inert. Global-`k`
  downbeats were rejected.
- **Validated map**: `tempo[]`/`meter[]` must be sorted ascending by
  `at.beats`; unsorted or duplicate keys fail fast.
- **`ticks_per_second`/`subdivisions_per_quarter_note`**: out of scope, still
  stored but unused.
- **`--bpm` semantics**: `carma metronome --bpm <n>` forces a constant tempo
  (single tempo segment; the tempo map is ignored) but still honors the meter
  map — downbeats still relocate where the meter changes. It overrides only the
  tempo axis (audition mode), not the meter.
- **Single-segment parity**: a one-entry `tempo[]`/`meter[]` project is
  byte-for-byte identical to the pre-map click timing, including the `--bars`
  boundary and the count-off.