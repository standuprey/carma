---
id: "02"
title: Merge captured curves into the document at stop
kind: AFK
blocked_by: ["01"]
touches: [config, daemon]
verify: service
unsafe_with: []
---

## Outcome
Stopping a take that captured automation writes the episode's curves into `project.json` under
`automation`, replacing the old curve only in the span the performer actually covered; the write
follows the `sources[]` write-back precedent (shared project lock, broadcast `config` event,
failure announced without failing the stop).

## Scope
- `daemon` stop path: when a take finalizes with captured automation (and capture started), merge
  the episode into the document — new `automation` members are created, existing curves for the
  same target+parameter get their points within the performed span (first to last live beat of
  that curve) replaced by the live points, points outside the span stay.
- Merge is atomic with the take finalize under the shared project lock (the same
  `append_take_source` pattern); a merge failure leaves the finalized take file intact and
  announces an `error` event stating the curves were not saved.
- Consecutive live points with identical values collapse into a single point; a curve that ends
  up with one or zero points after collapsing is dropped entirely.
- The write is announced as a `config` event with `Staged` effect (like the `sources[]` append).

## Example
```text
# before: automation.tracks.<id>.gain = [ {at beat 0, 0.5}, {at beat 16, 1.0} ]
# take performs gain moves between beat 4 and beat 8
# after : automation.tracks.<id>.gain = [ {at beat 0, 0.5}, {at beat 4, <live>}, ..., {at beat 8, <live>}, {at beat 16, 1.0} ]
# spans outside beat 4..8 untouched; the take WAV is finalized exactly as before (input only)
```

## Out of scope
Per-point editing, undo/redo, merging MIDI data, live application of the merged result (any
running session picks it up via ticket 03's notify or the next plan), the curve editor UI.

## Done when
- A scripted take with `send autom` moves, stopped cleanly, leaves the episode's points in the
  document at their exact recorded beats, with surrounding points preserved when present.
- A second take over the same span replaces only that span; identical consecutive values are
  collapsed; a curve reduced to nothing is removed.
- An injected merge failure (read-only project or fault-injected append) announces an `error`
  event and the stop still succeeds with the WAV intact.
- Reloading the written document (`carma send reload`) re-plans and plays the merged curve.
- `cargo test`, fmt and clippy are clean.
