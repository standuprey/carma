---
id: "04"
title: Live output route with sink swap, and verify live document application
kind: AFK
blocked_by: ["03"]
touches: [engine, docs]
verify: device
unsafe_with: []
---

## Outcome
Changing output route or bus routing mid-session drains in-flight quanta to the current sink,
then swaps at a quantum boundary with no audible glitch. A headless fake suite and a Scarlett
run sheet verify the live-apply behavior from tickets 02-04.

## Scope
- Live sink swap for output-route/bus edits: drains then switches at a boundary.
- Capture input is not a live target: it is chosen per `carma send record` (the `-p/--port` id,
  or the first `ports.inputs` port), never by `config set`.
- Headless `CARMA_DEVICES=fake` test suite covering tickets 02-04 apply semantics (tempo
  realign on beat, track/loop re-plan, drain-then-swap sink swap).
- A written Scarlett run sheet a human follows: tempo changed mid-take clicks land on the beat;
  a route change mid-playback has no glitch.

## Example
```text
# change the master bus output port while a session plays
config set buses[0].channel.output.port <new-id>
engine: drains queued quanta to the old sink, swaps at the boundary, no gap
# the take's capture input is unaffected: it was fixed by the `send record -p` that started it
```

## Out of scope
- Daemon write-back (automation capture); any file watcher; the transport state machine
  (epic 3).

## Done when
- Changing the output route mid-playback produces no audible glitch gap, and the new port
  receives audio at the boundary.
- The take's capture input is the one the `send record -p` selected; no `config set` changes it
  mid-take.
- The headless fake suite is green: tempo realign on beat, removed-clip stop, drain-then-swap.
- A human following the run sheet on a Scarlett confirms: a tempo change mid-take clicks land on
  the current beat, and a route change mid-playback has no glitch.