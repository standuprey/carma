---
id: "01"
title: Note input command/event pair, notes-only take, merge at stop
kind: AFK
blocked_by: ["00"]
touches: [protocol, daemon, engine, config]
verify: service
unsafe_with: []
---

## Outcome
A `note` command/event pair on the JSONL socket carries timed input: note-on/note-off
requests are accepted only during a notes-only take — the daemon stamps the session
frame on arrival, computes the gate from the paired on→off, echoes an `ok`, and
broadcasts a `note` event. `send record --track <midi-id>` starts that take (no input
device, no WAV), the pushed notes land frame-stamped in the take's episode and are
audible on the monitor mix through the instrument line, and `send stop` merges the
episode into the document as one note clip on the target track — the document/episode
wrinkle from automation capture, applied to notes.

## Scope
- `protocol` declares the `note` command (on/off with pitch and velocity, wire-agnostic
  field names left to the skeleton) and the broadcast `note` event; both are additive v1
  strings.
- `daemon` dispatches it: refused with a sync `err` while idle, during `send play`, or
  during an audio take (the `autom` refusal precedent); during a notes-only take it
  stamps, echoes `ok`, and broadcasts the event.
- `engine` plans a notes-only take from `send record --track <id>`: the id must name an
  existing `"type": "midi"` track — anything else fails before start. The take has no
  capture port and writes no WAV; count-off pre-roll and the metronome behave exactly
  like today (notes arriving inside the pre-roll are dropped). The target track's own
  clips are muted in its take bed; the click and every other track's clips still play.
  Pushed notes render audibly through the instrument seam from ticket 00.
- Stop merges, folded and non-destructive: notes captured by the take become one new
  note clip anchored at `position.beats` 0 — the take is anchored at the project
  start, so the count-off pre-roll (a performer cue) never becomes arrangement space
  and recorded content starts where it was actually played; each note sits at its
  clip-relative fractional-beat offset measured from the count-off end. A re-take
  simply appends a newer clip on top of whatever exists: nothing is removed,
  rewritten or deleted, and at playback the engine plays the newest take wherever
  clips overlap, keeping the older content silent underneath (older clips stay in
  the document for later editing). The merge works under the shared project
  lock, broadcasts one `config` event per changed document surface, and a merge
  failure announces an `error` without failing the stop (the automation merge
  precedent). A take aborted inside count-off leaves the document untouched. Recording
  into an audio track routes to ticket 03, not here.

## Example
```text
send note (on, pitch 60, velocity 100)   -> ok; broadcast note event
send note (off, pitch 60)                -> ok; gate = off-stamp - on-stamp
send note ... while idle                 -> err: no midi take recording
send record --track <audio-id>           -> err before start: not a midi track

# take from beat 8, notes at session beats 8.0, 8.5, 10.0:
stop -> "tracks[<idx>].clips[<n>]" config event;
       clip at position.beats 8.0 with notes at 0.0, 0.5, 2.0
```

## Out of scope
Audio-take `--track` clip placement (ticket 03), the `carma synth` process and the
virtual-keyboard client (ticket 02), quantizing or otherwise reshaping captured
notes.

## Done when
- Scenario: note on/off during a notes-only take echoes `ok` and broadcasts the
  paired `note` events; the echoed gate equals the off-minus-on frame span.
- Scenario: notes inside the count-off pre-roll are dropped; notes after capture
  start merge into one clip at the take-start beat with correct offsets, pitches,
  velocities and gates.
- Scenario: recording over a track with existing notes removes every note whose
  position falls inside the take's transport span and keeps the notes outside it;
  a re-take of the same span replaces the previous take's notes.
- Scenario: during the take the target track's existing clips are muted while the
  click and other tracks play; pushed notes are audible on the monitor.
- Scenario: a take aborted in count-off changes nothing in the document; a merge
  failure reports an `error` event and the stop still succeeds.
- Reviewer checks: every refusal path answers a sync `err` with a reason; workspace
  `cargo test`, fmt, clippy clean.

## Requirement confirmation

Confirmed 2026-12-16 in the start interview (5 questions, all settled):

1. A stray `note off` (no pending `on` for that pitch) answers `ok` with `gate: 0` —
   the request is accepted, it closes nothing; only idle/playing/audio-take are refusals.
2. `-p <port>` together with `--track` on `send record` is refused before start
   (a notes-only take has no capture port).
3. An empty take (no notes pushed) still removes the existing notes inside the take
   transport span, so a re-take of a span replaces the previous take's notes.
4. Status during a notes-only take reports `take: {"track": <id>, "notes": <count>}`;
   audio takes keep `take: {"out": ...}`.
5. Merge `config` events: `tracks[<idx>].clips[<n>]` when notes were captured (the
   appended clip), `tracks[<idx>].clips` when only removals changed the track, no
   event when nothing changed.

Wire shapes (field names are the skeleton's call): the `note` request is
`{cmd: "note", on: bool, pitch: 0-127, velocity?: 0-127}`, the broadcast is
`{type: "note", on, pitch, velocity?, gate?}` with the gate in session frames on
note-off; `record` gains an optional `track` field. The `ok` result echoes
`{pitch}` on note-on and `{pitch, gate: <frames>}` on note-off. CLI forms:
`carma send note on <pitch> <velocity>` / `carma send note off <pitch>` and
`carma send record --track <id>`.

Merge semantics: the stop position is the final session frame; the span in beats is
`[fractional_beat_at_frame(recording_offset), fractional_beat_at_frame(stop_frame)]`,
inclusive at both ends. Notes from the take become one clip at
`position.beats = take_start` with clip-relative offsets and `length.beats` at the
furthest note end; existing notes (clip position + at) strictly outside the span
survive, all others are removed. Take-bed: click + all other tracks' clips (audio and
midi) + pushed notes through the instrument seam; the target track's clips are muted
and the pushed-notes line survives a live replan.
