---
id: "01"
title: Capture automation live via send autom during a take
kind: AFK
blocked_by: ["00"]
touches: [protocol, cli, daemon, metronome, engine]
verify: service
unsafe_with: []
---

## Outcome
`carma send autom <tracks|buses>.<id>.<gain|pan> <value>` delivers a live value during a
recording take; the daemon timestamps it against the live grid, buffers it in memory as an
episode, and the take's monitor mix applies it immediately (the WAV stays input-only).
Outside a recording take the command is refused.

## Scope
- `protocol`: the request gains additive optional `target` and `value` fields, documented in the
  contract; version stays v1.
- `cli`: a `carma send autom <target> <value>` thin client, mirroring the other `send` commands.
- `daemon`: dispatch accepts `autom`; while a take records, converts the arrival frame to a
  fractional beat against the live grid and appends `{ beat, value }` to an episode-local buffer
  (in daemon memory only — project.json is untouched mid-take); refusals otherwise.
- `metronome`: a fractional variant of the beat lookup (frame -> f64 beats, interpolating inside
  the containing tempo segment) so sub-beat capture positions survive; the existing `beat_at_frame`
  stays for whole-beat callers.
- `engine`: the take path feeds the episode into the curve application built in ticket 00, so
  the performer hears their moves in the monitor mix immediately.

## Example
```text
$ carma send record -p <id>
$ carma send autom tracks.<id>.gain 0.7     -> ok; monitor gain is 0.7
$ carma send autom tracks.<id>.pan 0.0       -> ok
$ carma send stop                            -> take finalizes (see ticket 02)
$ carma send autom tracks.<id>.gain 1.0      -> err: no recording take
```

## Out of scope
Writing curves into project.json (ticket 02), live curve edits (ticket 03), MIDI capture
(deferred), range validation of values (they pass through as numbers, like today's gain/pan
write path), curve editing UI.

## Done when
- In a daemon protocol test with fake devices, `autom` during a take is acked and the episode
  holds the values in ascending beat order with the correct fractional beats.
- A mid-take tempo change time-splits correctly: points sent before the change convert against
  the old grid, points after against the new one.
- `autom` while idle, during count-off, or during a playback session answers a sync `err`.
- The monitor mix reflects a sent value within one quantum (asserted via the fake output sink
  or engine state), and the take WAV contains no automation-mixed audio beyond today's behavior.
- Protocol contract doc lists the `autom` command; `cargo test`, fmt and clippy are clean.
