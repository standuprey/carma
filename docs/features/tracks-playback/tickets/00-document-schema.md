---
id: "00"
title: Emit and parse the tracks/clips/buses/playback document
kind: AFK
blocked_by: []
touches: [config]
verify: cli
unsafe_with: []
---

## Outcome
`carma create` scaffolds the new project document — audio-tick timebase and the
`sources`/`tracks`/`buses`/`playback` blocks (the `docs/project.json` shape) —
and typed readers parse positions and blocks without touching documents they
did not create (a pre-schema project still opens and reads).

## Scope
- `config::create_project` writes the new scaffold: `ticks_per_second: 282240000`,
  `subdivisions_per_quarter_note: 960`, `sources: []`, `tracks: []`,
  `buses: [Master routed to the first output port id]`, `playback: {start: {audio: 0}, loops: []}`;
  `format`/`version`/`ports`/`metronome`/`tempo`/`meter` unchanged. Schema is additive, no version bump.
- Typed readers (mirroring `metronome_config`/`tempo_map`): `sources()`, `tracks()`
  (with `clips`), `buses()`, `playback_config()` — ids, paths, channel gain values,
  clip `position`/`length`/`content.offset`, loop `start`/`end`/`repeat_count`/`enabled`
  resolved into typed structs.
- Tick resolution: frames = `audio_ticks × sample_rate / ticks_per_second`, using the
  document's own `ticks_per_second` (a 48000-tps pre-schema document maps 1 tick = 1 frame).
  A position that does not resolve to an integer frame is an error, never floored/rounded.
- Missing or malformed entries fail fast like the tempo/meter maps (empty maps are valid:
  a project with no tracks parses; `send play` later reports 0 lines).

## Example
```
carma create projects demo -> projects/demo/project.json with tps 282240000, sources/tracks/buses/playback
resolve {audio: 282240000} @ tps 282240000 -> frame 48000       # 1 second
resolve {audio: 123}        @ tps 48000    -> frame 123          # pre-schema doc
resolve {audio: 123}        @ new doc     -> err "position must be an exact frame" (123 not divisible by 5880)
```

## Out of scope
Playing anything; bus semantics beyond parsing; automation ids on gain/pan/mute.

## Requirement confirmation
Confirmed 2026-12: scope stands as written — scaffold tps 282240000/spqn 960 plus
`buses: [Master → first output port]` and `playback: {start:{audio:0}, loops:[]}`;
readers parse well-formed docs and error on non-frame positions and a missing
`ticks_per_second`; pre-schema 48000-tps docs keep parsing with 1 tick = 1 frame;
fake device surface keeps scaffolding.

## Done when
- `create` writes the new scaffold; `carma config get` reads each new block.
- A pre-schema 48000-tps project opens with ticks==frames and empty tracks/loops.
- Non-frame positions fail with a concrete error; well-formed ones round-trip exactly.
- Scenario titles:
  - Empty project, no tracks: readers yield empty collections, no error.
  - Well-formed clip/loop positions resolve to the documented frame values.
  - A non-divisible position errors; a missing `ticks_per_second` is refused.
  - `fake` device surface (`CARMA_CAPTURE=fake`) still scaffolds a usable project.
