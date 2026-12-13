---
id: "03"
title: Live re-plan tracks, clips, gains, and playback loops
kind: AFK
blocked_by: ["02"]
touches: [engine, playback]
verify: cli
unsafe_with: []
---

## Outcome
Edits to `tracks`/`clips`/`gains` and `playback.loops`/`playback.start` re-resolve the running
playback plan (and the take's click/loop bed) at a boundary from the updated document: a removed
clip stops sounding, a loop-region change applies at the next seam, and a gain change is audible
within one quantum. No restart needed.

## Scope
- Marshal whitelisted track/clip/gain/`playback` edits into the running plan at a quantum boundary.
- A removed clip stops at the boundary; a loop-region edit adopts the new region at the next
  seam; a gain change lands within one quantum.
- The take bed (click + loop) re-plans live so an edited bed resumes without a gap.

## Example
```text
# remove a clip while a session plays
config set tracks[0].clips []   # at the boundary the clip stops; other clips continue
# grow playback.loops[0].end while it plays
-> the current lap runs to the old end, then adopts the new region at the next seam
```

## Requirement confirmation
Confirmed 2026-12:
- A track/clip/gain notify rebuilds the running session's playback plan (clip lines + loop sections
  for a playback session; TakeClickLine/TakeClipLine click+clip bed for a take) from the updated
  document and swaps it atomically under the render workers' `playback` mutex, so it lands at a
  quantum boundary. Scope = changed document, rebuilt plan, boundary-to-boundary: removed clips stop,
  a clip gain change is audible within one quantum, and a mid-take edited loop bed re-plans with no
  restart.
- `playback.loops[...].end` edit adopts the new region at the next quantum boundary from the updated
  document. No seam-preserving anchor: the fold mapping is rebuilt directly, so a mid-lap jump is
  accepted (not required to finish the old lap first).
- `playback.start` live-edit has no effect on the running session; it takes effect on the next
  `send play` only. Moving the playhead mid-session is a separate future `send move` action and is
  not this ticket.
- Out of scope (unchanged): tempo/meter rebase (ticket 02); output route and bus routing with sink
  swap (ticket 04).

## Out of scope
- Tempo/meter grid rebase (ticket 02); output route and bus routing with sink swap (ticket 04).

## Done when
- Removing a clip mid-playback stops it at the boundary with no restart of the session.
- Editing `playback.loops[...].end` mid-playback: the new region takes effect at the next render
  boundary; a mid-lap remap is accepted (a growth adopts the extra length, a shrink folds
  immediately — no seam-preserving anchor).
- A clip gain change becomes audible within one quantum.
- Mid-take, an edited loop bed re-plans and resumes without a gap or seam click.