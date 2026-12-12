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

## Out of scope
- Tempo/meter grid rebase (ticket 02); output route and bus routing with sink swap (ticket 04).

## Done when
- Removing a clip mid-playback stops it at the boundary with no restart of the session.
- Editing `playback.loops[...].end` mid-playback: the lap continues to the old end, then the new
  region takes effect at the next seam.
- A clip gain change becomes audible within one quantum.
- Mid-take, an edited loop bed re-plans and resumes without a gap or seam click.