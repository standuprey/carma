---
id: "02"
title: "Stream state, position and error events to subscribers"
kind: AFK
blocked_by: ["01"]
touches: [protocol, daemon, engine]
verify: cli
unsafe_with: []
---

## Outcome

Connections that opt in with a `subscribe` request receive `state`, `position`
(throttled 10–30 Hz, ~20 Hz) and `error` events while a take runs;
non-subscribers receive none. Async failures (e.g. disk full mid-take) surface
as an `error` event and return the daemon to idle. The `hotplug` event type is
declared in the protocol but never emitted in this epic.

## Scope

- `protocol`: the `subscribe` request (event-name list), the event messages
  `state` (`idle` | `recording` — no separate count-off state), `position`
  (session clock frames, count-off included), `error` (async failures only),
  and `hotplug` (declared, never emitted). Events carry no `id`.
- `daemon`: a per-connection subscription registry and broadcast to subscribed
  connections only; sampling the engine's session position at 10–30 Hz while a
  take is active; converting the engine's async write errors into `error`
  events followed by `state: idle`.
- `engine`: a small accessor for the session clock position (count-off
  included) so position events and status can report pre-roll frames.
- Test seam: the daemon lib accepts an injectable recorder factory (mirroring
  `engine`'s `with_recorder_factory`) so a disk-full take is reproducible
  headless in daemon-level tests.

## Example

```text
# pseudocode
send {"cmd":"subscribe","events":["state","position","error"]} -> ok, id echoed
send {"cmd":"record"}
  <- event {"type":"state","state":"recording"}
  <- event {"type":"position","frames":…}    # ~every 50 ms while recording
send {"cmd":"stop"}
  <- event {"type":"state","state":"idle"}
# induced disk-full mid-take (injected recorder factory):
  <- event {"type":"error","error":"disk full: …"}   # reason names the failure
  <- event {"type":"state","state":"idle"}
```

## Out of scope

- Emitting `hotplug` events — no device-change source exists yet; the type is
  reserved by the protocol contract.
- Play/pause/stop transport states beyond record (epic 3).
- Any `beat`-cadence event — the per-beat indicator stays a CLI console concern.

## Done when

- A subscribed connection receives `state` for idle→recording→idle transitions
  and `position` events while a take is active at a cadence between 10 and 30
  Hz; an unsubscribed connection receives neither.
- Position events start at 0 during the count-off pre-roll (session clock
  counts pre-roll frames) and continue through the take.
- A take with an induced write failure emits one `error` event whose reason
  names the failure, state returns to `idle`, and the partial WAV is finalized.
- `hotplug` exists as a documented event type and no code path produces it.

## Requirement confirmation

Confirmed 2026-12-10 (session 01a25d65). Two settled decisions:

- `subscribe` validates its event list: an empty/absent list is refused with
  `subscribe requires at least one event`, and an unknown name with
  `unknown event: <name>`. `hotplug` is subscribable (declared by the
  protocol, never emitted in this epic).
- Events are a live stream, not a snapshot: a connection subscribing
  mid-take receives only events emitted after its subscribe request, with no
  immediate current-state echo.

Scope and acceptance as written above; in particular the daemon samples the
session clock (count-off included) at ~20 Hz (10-30 Hz contract) while a
take runs, `position` events start at 0 during the count-off pre-roll,
non-subscribers receive no events, and an async write failure emits one
`error` event (naming the failure), finalizes the partial WAV and returns
the daemon to idle.
