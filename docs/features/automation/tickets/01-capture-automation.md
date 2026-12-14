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
episode, and the take's monitor mix applies it immediately. A take records input audio to a WAV
by default (the WAV stays input-only), or — `carma send record --automation-only` — captures
automation with no WAV and no input device. Outside a recording take the command is refused.

## Scope
- `protocol`: the `autom` request gains additive optional `target` and `value` fields, and the
  `record` request gains an additive optional `automation_only` boolean, documented in the
  contract; version stays v1.
- `cli`: `carma send autom <target> <value>` (target one positional, value one positional) and
  `carma send record --automation-only`, thin clients mirroring the other `send` commands.
- `daemon`: dispatch accepts `autom`; while a take records, hands the engine the arrival frame,
  target and value so the engine appends `{ beat, value }` to an episode-local buffer (in daemon
  memory only — project.json is untouched mid-take); refusals otherwise. The `record` handler
  passes `automation_only` through to the take plan.
- `metronome`: a fractional variant of the beat lookup (frame -> f64 beats, interpolating inside
  the containing tempo segment) so sub-beat capture positions survive; the existing `beat_at_frame`
  stays for whole-beat callers.
- `engine`: the take path feeds the episode into the curve application built in ticket 00, so the
  performer hears their moves in the monitor mix immediately. A default take plans as today
  (input WAV + monitor bed + metronome click). An `--automation-only` take plans without a
  recorder and without resolving an input device, paced by the session clock with the monitor bed
  + click still playing so the performer hears what they are automating.

## Example
```text
$ carma send record -p <id>
$ carma send autom tracks.<id>.gain 0.7     -> ok; monitor gain is 0.7
$ carma send autom tracks.<id>.pan 0.0       -> ok
$ carma send stop                            -> take finalizes (see ticket 02)
$ carma send autom tracks.<id>.gain 1.0      -> err: no recording take

$ carma send record --automation-only
$ carma send autom tracks.<id>.gain 0.7      -> ok; jogs the monitor mix, no WAV
$ carma send stop                            -> episode held in memory (see ticket 02)
```

## Out of scope
Writing curves into project.json (ticket 02), live curve edits (ticket 03), MIDI capture
(deferred; a MIDI input is detected from the port type with no extra syntax), range validation of
values (they pass through as numbers, like today's gain/pan write path), curve editing UI.

## Requirement confirmation

Confirmed in the start interview (2026-12-14):

- **Unknown targets:** an `autom` target whose shape is not `tracks|<buses>.<id>.gain|pan`, or
  whose id matches no track/bus in the document, answers a sync `err`. Only a valid target is
  captured. (Values are not range-validated; they pass through as numbers.)
- **Interpolation:** segments between captured points apply **linear** in the monitor mix (moves
  glide instead of stepping, per the engine's curve-glide rule). The episode itself stores bare
  `{ beat, value }`; ticket 02 decides the written `intp`.
- **Episode ownership:** the episode lives inside the engine's take. The daemon hands the engine
  `(target, session_frame, value)` and the engine converts the frame to a fractional beat against
  its live grid (which exists for every take, including metronome-less and automation-only ones)
  and applies it.
- **Contract/additive fields:** `autom` gains `target` (string) and `value` (JSON number); `record`
  gains `automation_only` (bool, absent/false = the default audio+automation take). v1 unchanged.
- **Automation-only take:** folded into this ticket. No recorder, no WAV, no `register_take_source`,
  no input-device resolution; the monitor bed + metronome click still run, paced by the session
  clock; `status`/`stop`/count-off report the no-output shape; ticket 02's merge fires on it too.
- **Refusals:** `autom` answers a sync `err` while idle, during count-off (capture not started),
  or during a playback session.
- **Interface change:** the `playback` crate's curve machinery (`Curve`/`ChannelMix`) becomes a
  public API so the engine's take path can apply the episode (recorded in the ticket todo and noted
  in the PR).

## Done when
- In a daemon protocol test with fake devices, `autom` during a take is acked and the episode
  holds the values in ascending beat order with the correct fractional beats.
- A mid-take tempo change time-splits correctly: points sent before the change convert against
  the old grid, points after against the new one.
- `autom` while idle, during count-off, or during a playback session answers a sync `err`.
- An `autom` target with a bad shape or an unknown id answers a sync `err`.
- The monitor mix reflects a sent value within one quantum (asserted via the fake output sink
  or engine state), and the take WAV contains no automation-mixed audio beyond today's behavior.
- An `--automation-only` take accepts `autom` and stop finalizes with no WAV file and no
  `register_take_source`, running the monitor bed + click on the session clock.
- Protocol contract doc lists the `autom` command and the `automation_only` flag; `cargo test`,
  fmt and clippy are clean.