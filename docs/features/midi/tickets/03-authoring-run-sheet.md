---
id: "03"
title: Audio-track authoring, record --track clip placement, and the midi run sheet
kind: HITL
blocked_by: ["00", "01", "02"]
touches: [cli, config, daemon, docs/tests]
verify: service
unsafe_with: []
---

## Outcome
The authoring surface closes: `carma create audio-track [--source <source-id>] [--output
<bus-id>]` scaffolds an audio track (with `--source`, one clip at position 0 referencing
the source, so a just-recorded take becomes playable immediately), and `send record
--track <audio-id>` records the normal audio take and, at stop, appends the take's WAV
as a clip on that track at the take-start position — without `--track` behavior is
unchanged. `docs/tests/07-midi.md` documents and validates the whole no-hardware flow on
this machine, and the roadmap/docs are updated.

## Scope
- `cli` adds `carma create audio-track [--source <id>] [--output <bus-id>]`: a direct
  document write like `carma create midi-track` (ticket 00) and `carma import` — no
  daemon required, a `config` notify sent when a daemon is up; `--output` defaults to
  the first bus. With `--source`, the returned track contains one clip at audio-tick
  position 0 referencing that source.
- `daemon`/`engine`: `send record --track <audio-id>` — the id must name an existing
  `"type": "audio"` track, validated before start like the input-port check. The take
  itself is today's audio take (input port, WAV, count-off, click bed unchanged); only
  the stop changes: the take's WAV registers as a source as today and a clip is appended
  to the named track at the take-start position with the recorded frame length. The
  target track's clips are muted in its own take bed, as for midi takes. A take without
  `--track` places no clip (today's behavior).
- `docs/tests/07-midi.md`: the Scarlett-free procedure on this machine — create a midi
  track, run a vkey take against the metronome, stop (merge), octave-shift while playing,
  play back; headless (fake surface) by default, a real PipeWire output variant when one
  is present. `docs/history.md` and `docs/directions.md` close the epic.

## Example
```text
carma create audio-track --source <just-recorded-source-id>
  -> tracks[] gains an audio track with a clip at position 0 referencing the source

send record --track <audio-id>      # audio take as today
... Ctrl-C / send stop
  -> WAV in media/ + registered source (as today)
     + one clip appended to <audio-id> at the take-start position

send record --track <audio-id> with an unknown id
  -> sync err before anything starts
```

## Out of scope
Audio clip take-start placement variants (loop folding, punch-in/out). Any new
authoring beyond the two create commands.

## Requirement confirmation

Confirmed 2026-12-17 with the ticket owner after the ticket-start interview.

- `carma create audio-track [--source <id>] [--output <bus>]` is a direct document write
  like `create midi-track` (config notify `tracks[<index>]` when a daemon is up; unknown
  bus / no buses fail fast). With `--source`, the track carries one clip at
  `position.audio = 0` whose `length.audio` is the source's full length from its
  `frames`; a `sources[]` entry without `frames` is refused (a playable clip needs a
  length). Track shape: `name "Audio Track"`, `type "audio"`, channel gain 1.0 / pan
  0.0 / mute false, clips as above or empty.
- The input-port selector on `send record` is spelled explicitly `--input-port`
  (`-p`/`--port` stay as accepted aliases). `--track <audio-id>` records today's audio
  take (input port, WAV, count-off, click bed) with the first input port when no
  `--input-port` is given; the target must name an existing audio track, validated
  before start like the input-port check. `--input-port` together with `--track` is
  refused only when the target is a midi track (a notes-only take has no capture
  port); the CLI no longer refuses the pair up front — the daemon dispatches on the
  track kind.
- At stop, the audio take's WAV registers as a `sources[]` entry as today and one clip
  is appended to the target track anchored at position 0 — the WAV already begins at
  capture, so like a midi take the take starts the arrangement and the count-off never
  becomes arrangement space — with `length` = the recorded frame count in ticks,
  referencing the registered source. A plain append: no removal/displacement of
  overlapping clips. At playback the same take-fold rule as midi applies: the newest
  audio clip on a track sounds wherever clips overlap and older clips stay in the
  document, silent underneath. A take without `--track` places no clip.
  Status/stop results for audio takes stay as today
  (no `take.track` echo).
- The target track's own clips are muted in its own take bed (plan and replan); other
  tracks and the click play as before.
- `docs/tests/07-midi.md` runs the whole midi epic headless on this machine (fake
  surface by default; a real PipeWire output variant documented for when a device is
  present) and its results are recorded; `docs/history.md` and `docs/directions.md`
  close the epic. Engine and `playback`-crate edits are in scope per the ticket's
  Scope text ("daemon/engine"); the touches list is [cli, config, daemon, docs/tests].
  Acceptance: the ticket's Done-when scenarios verbatim.

## Done when
- Scenario: `carma create audio-track --source <id>` writes a track whose first clip at
  position 0 plays the source; `--output` routes to the named bus; without `--source`
  the track is empty.
- Scenario: `send record --track <audio-id>` still writes the WAV and registers the
  source, and now also appends a clip at the take-start position; without `--track` no
  clip is placed; an unknown track id fails before start.
- Scenario: the target audio track's clips are muted while recording into it; other
  tracks and the click play as before.
- Scenario: `docs/tests/07-midi.md` runs end to end on this machine without a Scarlett
  (fake surface by default) and its results are recorded; directions/history updated.
- Reviewer checks: no existing take behavior regressed (audio takes without `--track`);
  workspace `cargo test`, fmt, clippy clean.
