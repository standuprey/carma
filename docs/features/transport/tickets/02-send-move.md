---
id: "02"
title: send move with a one-shot idle playhead and live playback jump
kind: AFK
blocked_by: ["01"]
touches: [engine, daemon, protocol, cli]
verify: cli
unsafe_with: []
---

## Outcome
`carma send move <pos>` sets the transport position from a musical position (`bar.beat[.subdiv]`)
or an absolute frame. While `idle` it sets a one-shot playhead in daemon memory that the next
`send play` starts from (document `playback.start` unchanged). While `playing` it jumps the running
playback session to that absolute timeline frame and continues. Refused during `recording` and
`count-off`; unparsable positions answer a sync error.

## Scope
- Engine: resolve `bar.beat[.subdiv]` through the tempo/meter maps (`ClickLine` beat math) to a
  sample frame (round to sample). Add a way to jump a live playback worker to a position: rebase the
  worker's elapsed/render origin so the clock continues from the moved frame.
- Daemon: `move` command; a transient playhead field on `ServerState` (never project.json). An
  idle `move` stores it; the following `send play` uses it and clears the override (later plays use
  `playback.start` again). A `playing` move resolves the frame and jumps the active session.
- Refuse `move` while recording or in count-off; `move` with no argument or an unparsable position
  returns a sync `err` naming the parse failure.
- On a looped playback session, `move` targets the absolute timeline; loop folding applies from the
  new position as usual.
- CLI: `carma send move <pos>` (position is a positional argument on the wire).

## Example
```text
carma send move 3.2            # idle: next send play starts at bar 3, beat 2 (one-shot)
carma send play                # plays from that frame; the override is consumed
carma send play                # (a later play) uses playback.start again

carma send play                # state: playing at some frame
carma send move 1.1            # jumps the live session to the downbeat of bar 1; playing continues
carma send move 3.2.1          # bar 3 beat 2 subdivision 1 (only meaningful with subdiv resolution)

carma send record              # state: count-off / recording
carma send move 1.1            # error: "cannot move while recording"
carma send move banana         # error: unparsable position
```

## Requirement confirmation

Confirmed 2026-12-13 (dev-turbo requirements interview, all three recommendations accepted):

1. **Subdivision resolution:** the beat is subdivisible into a fixed constant of 4 equal parts (`bar.beat.subdiv` subdiv 1-based; subdiv 1 is the beat onset). `bar.beat` maps to a beat index and sample frame via the tempo/meter maps (`ClickLine` beat math); a sub-beat offset is `round`ed to a sample. The document's tick grid (`subdivisions_per_quarter_note`) is not used for `move` positions.
2. **Bar boundaries follow the meter map:** `bar` is counted against the real `meter[]` map, so a meter change mid-song shortens/lengthens subsequent bars.
3. **Idle one-shot lifetime:** the transient playhead lives in daemon memory (never project.json) until a later `send play` consumes it; a new idle `move` overwrites it; it has no expiry and a `record`/other command does not clear it.

A successful `move` (idle or playing) answers `{"position": <frame>}`.

## Out of scope
- `move` during recording or count-off (refused).
- Persisting the playhead anywhere (it is transient daemon memory).
- Any change to `playback.start` semantics in project.json.

## Done when
1. Headless: `carma send move 3.2` while idle, then `carma send play`, starts the session at bar 3
   beat 2's frame; the next `send play` starts at `playback.start` again (override consumed).
2. `carma send move <absolute-frame>` while playing jumps the session to that frame and it continues
   rendering from there (position grows from the moved value).
3. `move 3.2.1` resolves a subdivision on the current tempo/meter map to a sample frame (rounded).
4. `move` while recording or in count-off returns an error and changes nothing.
5. `move banana` / `move` with no argument returns a sync `err`.
6. A looped playback session: a `move` to an absolute frame plays through normal loop folding from
   that frame.
7. fmt + `cargo test` green.