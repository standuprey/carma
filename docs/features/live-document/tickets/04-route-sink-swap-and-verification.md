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

## Requirement confirmation (2026-12-13)

Confirmed by the user in session:

- **Sink authority (Option A):** a take's sink follows the clip route whenever clips exist; the
  click rides the same sink. `metronome.output.port` remains the routing key only for clipless
  takes and the standalone `carma metronome`. The plan-time "clips vs metronome must agree"
  validation is removed; the take's output port is the resolved bus route.
- A mid-session route/bus edit drains in-flight quanta to the current sink, then swaps at the
  quantum boundary, for playback sessions and takes alike; capture input stays per
  `send record -p` and is never a `config set` live target.
- Fake surface gains a second output device ("Fake Speakers") so `CARMA_DEVICES=fake` can
  resolve a distinct second route; `carma devices` fake output grows 2 → 3.
- Daemon wires `buses` into `is_replan_key` (minimal change outside `touches`, mirroring 03's
  daemon wiring for `tracks`/`playback.loops`), so a bus edit triggers `replan_session`.
- Run sheet lives at `docs/run-sheet-scarlett-live-apply.md` (top-level).
- 03's `playback_replan_refuses_a_document_routing_to_a_different_output_port` is reworked into
  the drain-then-swap test: a route change now succeeds with a sink swap; an unresolvable route
  still fails cleanly and keeps the old plan.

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