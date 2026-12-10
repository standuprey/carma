---
id: "03"
title: "Verify daemon takes on the Scarlett"
kind: HITL
blocked_by: ["02"]
touches: [daemon, cli]
verify: cli
unsafe_with: []
---

## Outcome

A human verifies the daemon path end-to-end on the real Scarlett Solo: the
daemon runs, a take started via `carma send record` captures the guitar input
with the metronome audible and the click absent from the WAV, `carma status`
shows the position advancing live, and `carma send stop` finalizes a clean take
into `media/`. This is the acceptance evidence fake-mode tests cannot produce.

## Scope

- Document the manual procedure (like `docs/test_recording.md` for v0)
  covering: daemon start, socket path, `send record` on the Scarlett input with
  headphones as output, live position via `carma status`, `send stop`, WAV
  playback check, and the fail-fast cases.
- Run the procedure and record observed results as acceptance evidence.

## Example

```text
# pseudocode
carma daemon -c projects/good_carma/project.json
carma send record          # count-off clicks audible; position advances in `carma status`
[play guitar]
carma send stop            # take written to media/take_*.wav
# play the WAV: guitar take, no metronome click
# stop the daemon, then:
carma send record          # exit nonzero, "no carma daemon on <path>"
carma status               # exit nonzero, same
```

## Out of scope

- Any code changes or bug fixes — findings are reported, not fixed here (fixes
  become follow-up tickets if the epic is still open).

## Done when

- `carma daemon` + `carma status` show `idle`; `carma send record` starts the
  take with count-off clicks audible through the headphones and the position
  advancing in repeated `carma status` snapshots.
- `carma send stop` yields a WAV in `media/` that plays back the guitar take
  with no metronome click, and the take starts after the count-off.
- With the daemon stopped, `carma send record` and `carma status` fail fast
  with a clear error and a nonzero exit.

## Requirement confirmation

Confirmed 2026-12-10: deliverable is a new manual procedure doc
`docs/verify_daemon_scarlett.md` mirroring `docs/test_recording.md` (daemon
start, socket path, `send record` on the Scarlett Inst/Line with headphones as
output, live `carma status` position, `send stop`, WAV playback check, and the
fail-fast cases with the daemon stopped). Zero code changes; findings become
follow-up tickets. Prep uses a fresh project created on this machine (Scarlett
must be the first input, metronome enabled and routed to the Scarlett
headphones), same pattern as the v0 doc. The human runs every command and
reports observed results per step; observed evidence is recorded as acceptance
evidence. Done when is the checklist above.

Scope overrides (2026-12-10), each by explicit user request:
- `carma send record -p <input_port_id>`: protocol `Request` gains an optional
  `port` field; daemon `record` selects it via `plan_record`; the CLI parses
  `-p/--port` alongside `-c`. Additive and wire-compatible — a request
  without a port omits it. The doc's Step 1 no longer rewrites `ports.inputs`;
  the port id is read with `config get` and passed with `-p`.
- `carma config set <path> <value>` treats a non-JSON value as a bare string
  (JSON when it parses), so a port id needs no quotes; a value with spaces
  still uses JSON quoting. `docs/test_recording.md` (v0) still documents the
  now-wrong `tempo.0.bpm` dot-index form.
- The run sheet uses bracket-index `tempo[0].bpm` (dot `tempo.0.bpm` wrote an
  object key that replaced the `tempo` array and failed the engine with
  "empty tempo map").
