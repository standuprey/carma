---
id: "00"
title: Play automation curves from the document
kind: AFK
blocked_by: []
touches: [config, metronome, playback, engine]
verify: service
unsafe_with: []
---

## Outcome
Gain and pan curves stored in project.json's new `automation` member are applied to the
corresponding track or bus in real time — in playback sessions and in a take's monitor mix —
at quantum boundaries, deterministically reproduceable through the offline render path.

## Scope
- `config` reads/writes `automation.tracks.<id>.gain|pan` and `automation.buses.<id>.gain|pan`
  as ordered breakpoint arrays `{ "at": { "beats": <f64> }, "value": <number>, "intp"?: "hold"|"linear" }`,
  keyed by the target's id; a missing `intp` means `hold`. No other document member changes;
  documents without `automation` behave exactly as today.
- `engine` applies a curve by replacing the static `channel.gain`/`pan` value of the covered
  parameter (no double-application); parameters without a curve keep their static value.
  Application happens once per quantum at the window start position, with a linear ramp across
  the window so a value change between quanta glides instead of clicking.
- Beat-keyed points bind to frames once per session plan through the existing `frame_of_beat`
  conversion (the same grid machinery that drives the click line), so a tempo/meter map change
  relocates the curve with the grid.
- Outside its first and last point a curve sustains the nearest edge value.

## Example
```text
# project.json (pseudocode shape)
"automation": { "tracks": { "<track-id>": {
  "gain": [
    { "at": { "beats": 0.0  }, "value": 0.5 },
    { "at": { "beats": 4.0  }, "value": 1.0, "intp": "linear" }
  ] } } }

# playback at 120 bpm, 4/4: beat 0 starts at frame 0, beat 4 at frame 96000;
# a linear gain sweep 0.5 -> 1.0 renders across those frames; before beat 0 gain stays 0.5,
# after beat 4 gain stays 1.0. A track without a "gain" curve keeps its static channel value.
```

## Out of scope
Capture (`send autom`), the stop-time document merge, live curve edits via `config` notify,
MIDI capture, route/mute/plugin-parameter automation, curve editing UI, writing automation
into the recorded take WAV (stays input-only).

## Done when
- Offline rendering a project with the curve above yields the gain values 0.5 at beat 0, 1.0 at
  beat 4, interpolated between, sustained before and after — asserted via `render_quantum` at
  known frames.
- A `hold` point pair renders a jump at the second point; a `linear` pair renders a ramp.
- A track without a curve for a parameter renders with its static gain (no double-application).
- Bus gain automation scales the mixed output; a pan curve moves the stereo balance.
- Changing `tempo[]` and re-planning relocates the curve with the new grid (points land on the
  new beat frames, checked against the metronome frame math).
- `cargo test`, `cargo fmt --check` and `cargo clippy` are clean.
