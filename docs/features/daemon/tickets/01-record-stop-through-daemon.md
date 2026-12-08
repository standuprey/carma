---
id: "01"
title: "Record and stop takes through the daemon"
kind: AFK
blocked_by: ["00"]
touches: [daemon, cli, engine]
verify: cli
unsafe_with: []
---

## Outcome

`carma send record` starts a take on the daemon: it re-opens the project file,
resolves ports exactly like `carma record`, honors optional `port`/`out`
overrides, and starts the engine with its count-off pre-roll and metronome
line. `carma send stop` ends and finalizes the take. `carma status` reports
`recording` with a growing frame count while a take is active. Sync planning
failures (bad project, unresolved port, no input port) come back as `err`
responses before anything starts; a second `record` while recording is refused.
The daemon holds transport position and current take in memory only and never
writes the project file.

## Scope

- `daemon`: on `record`, re-open the project file and build the engine via the
  existing `plan_record` path (the `CARMA_CAPTURE=fake` hook still applies);
  on `stop`, finalize and report written frames; keep exactly one engine per
  take in daemon memory. Sync failures surface as `err` responses.
- `cli`: `carma send record` / `carma send stop` argument parsing (`port` and
  `out` overrides, CLI-mirroring semantics) and result printing.
- Signal handling now covers an active take: SIGINT/SIGTERM finalize the take
  and exit the daemon (installed once at daemon start, not per invocation).
- `engine`: no new API expected; `plan_record` already provides the take plan
  (position accessor for events lands in ticket 02).

## Example

```text
# pseudocode
send {"cmd":"record"}          -> ok {"out":".../media/take_20261203_....wav"}
carma status                   -> {"state":"recording","written_frames":…}
send {"cmd":"record"}          -> err {"error":"already recording"}
send {"cmd":"stop"}            -> ok {"written_frames":…}; WAV finalized, valid header
project.json                   -> byte-identical before and after the round trip
send {"cmd":"record","port":"missing-id"} -> err {"error":"no input port with id missing-id"}
```

## Out of scope

- Events and subscription, including `error` events (ticket 02).
- Live project-file application or any mid-take re-read (epic 2).
- Duplicating the per-beat `.`/`|` indicator — that stays a `carma record` CLI
  concern.

## Done when

- `send record` with no overrides records from the first input port to
  `media/take_<timestamp>.wav`; `port` and `out` overrides are honored exactly
  as `carma record -p/-o`.
- `carma status` shows `recording` with a growing written-frame count while a
  take is active, and `idle` after `stop`.
- `send stop` finalizes a valid 48 kHz WAV whose frame count matches the last
  status value; with the metronome enabled the click is audible through the
  sink but absent from the WAV and the count-off pre-roll is cut from the take.
- `record` with a bad project file, an unresolved port, or no input port
  returns an `err` response and starts nothing; `record` while recording
  returns `already recording`.
- SIGINT during a take finalizes the WAV and exits the daemon; the socket path
  is removed and the WAV remains valid.
- The project file's bytes are unchanged after a full record/stop round trip.
