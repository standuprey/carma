---
id: "03"
title: Apply live curve edits at quantum boundaries
kind: AFK
blocked_by: ["00"]
touches: [daemon, config, engine]
verify: service
unsafe_with: []
---

## Outcome
A `config set automation...` write followed by the usual notify is acked `eligible` and the
running session re-binds the affected curve at the next quantum boundary — in playback sessions
and in a take's monitor mix. Curve edits become "just another volatile document member", riding
the same live-apply machinery as tracks/playback/buses.

## Scope
- `daemon` `config` notify: `automation` joins the whitelist as its own replan bucket (a
  `config automation...` notify re-binds curves, without touching the tempo/meter rebase or the
  tracks/playback/buses replan buckets).
- `engine`: re-binding beat-keyed points to frames reuses the ticket 00 binding path, swapped at
  the next quantum boundary under the same mutex the replan machinery uses; a malformed curve
  fails the live apply with a sync `err` while the old curve keeps playing.
- `config` validation: `automation` values round-trip through the project document like any other
  member; non-live keys (e.g. `sources`) keep answering `staged`.

## Example
```text
$ carma send play                                  # playing a project with an existing gain curve
$ carma config set automation.tracks.<id>.gain[0].value 0.2
# client then notifies config automation.tracks.<id>.gain -> ack "eligible";
# audibly the gain moves to 0.2 within one quantum of the next boundary
$ carma config set automation.tracks.<id>.gain[0].value nope
# notify -> sync err "could not rebind"; the previous curve keeps playing
```

## Out of scope
Capture and the stop-time merge (tickets 01/02), tempo/meter rebase behavior changes, new
commands, curve editing UI, protocol version changes.

## Done when
- A notify on an `automation` key answers `{ "effect": "eligible" }` and a running playback
  session reflects the edited value within one quantum (fake-device test).
- The same applies mid-take: an edit reaches the monitor mix at the next boundary.
- A malformed automation value fails the live apply with a sync `err`; the previously playing
  curve is untouched (asserted by continuing playback output).
- A non-live key like `sources` is still acked `staged`; `carma send reload` rebinds curves from
  the document like the other live keys.
- `cargo test`, fmt and clippy are clean.
