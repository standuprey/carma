---
id: "02"
title: "Stateful session semantics: sequential passes, move restart, tails"
kind: AFK
blocked_by: ["01"]
touches: [engine, audio-io, protocol]
verify: cli
unsafe_with: []
---

## Outcome

Stateful instruments render the way plugins actually work: windows are processed in ascending order, a loop lap replays its content through the instrument again, `send move` restarts the pass from the target, `pause` freezes host processing, and a midi line keeps ringing past its last note while the instrument reports remaining tail. Deterministic (pure-window) instruments keep today's behavior under `move`.

## Scope

- Sequential session rendering in the midi line and the host session protocol; loop laps feed the same content again per lap (fixed lap count → deterministic).
- `send move` while stateful midi content plays: the host pass restarts from the target position with fresh instrument state (the playhead move is honored, state reset documented). Pure-window lines (tone double) keep the existing jump-without-reset behavior.
- `pause` freezes the session and host processing; resume continues from the frozen position.
- Tail: the seam carries the instrument's remaining tail; a midi line's render span extends past its last note for `tail` frames. A take or session `stop` still cuts, exactly as today.

## Example

```text
# stateful instrument whose state is observable (e.g. sums fed notes)
play -> counter 5
move 3.1 while playing -> counter resets; audio continues from bar 3
pause -> no further host processing while frozen; resume continues

# tail
midi clip, last note ends at frame F, instrument tail = 12000 frames
line renders [clip.start, F + 12000) ; after F the plugin rings, past F+12000 silence
stop mid-tail -> session ends; the take WAV is unchanged in length
```

## Out of scope

Offline render padding (the render epic consumes the tail later); snapshot/restore of plugin state across jumps; latency compensation; parameter automation.

## Done when

- A synthetic stateful test instrument proves: `move` mid-playback resets its visible state and plays from the target; a loop lap feeds the content through the instrument again; `pause` blocks further processing; resume continues at the frozen position.
- A tail-reporting synthetic instrument: the midi line rings exactly `tail` frames past the last note, then silence.
- The tone double still byte-matches the fast path under `move` and loop folds (no regression in pure-window behavior).
- Scenario titles: move restarts a stateful pass from the target; move leaves the tone double jumping as today; pause freezes/resumes host processing; loop laps replay content per lap; a line rings for the reported tail then stops; stop cuts mid-tail without changing the take WAV.