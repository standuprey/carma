---
id: "00"
title: Keep a single long-lived PipeWire session and enumerate devices from graph events
kind: AFK
blocked_by: []
touches: [audio-io, engine]
verify: cli
unsafe_with: []
---

## Outcome

The PipeWire backend holds one long-lived session (one mainloop/core on a dedicated
worker thread) per client process. Device listing reads a cached registry snapshot
kept up to date by graph add/remove events, so no command spins up a throwaway
connection per call, and device change notifications exist for later hot-swap work.

## Scope

- Add a `PipeWireSession` in `audio-io`: a worker thread owns the `MainLoop`/
  `Context`/`Core`; the shared handle is `Arc`-based and messages the thread over
  post + response channels. No PipeWire object is touched from a caller thread.
- Keep a cached device snapshot fed by registry `global` add/remove events.
- Refactor `list_nodes`, `list_capture_devices`, `list_devices`, `find_node` and
  `find_capture_device` to read the cached snapshot through the shared session
  instead of establishing a new mainloop/core/registry per call.
- Add a stable logical key to `Device` (canonical node name / serial) alongside the
  transient raw node id, so a re-plugged device can be matched later.
- Route `PipeWireAudioSource` and `PipeWireOutputSink` stream opens through the
  shared session's core instead of each spawning its own mainloop.
- Keep the `CARMA_DEVICES=fake` and `CARMA_CAPTURE=fake` hooks working on the read path.

## Example

```text
carma devices           -> session A starts on first use; snapshot served
carma devices (again)   -> same session A reused; no new connection
spawn a loopback node   -> snapshot gains it; a change event fires
remove the loopback     -> snapshot drops it; a change event fires
replug the loopback     -> device resolves to the same stable key on a new node id
```

## Out of scope

Live reconnection of a take in progress when a device is unplugged mid-recording
(a separate follow-up that strings the stable key and change events together).
MIDI, multiple concurrent sessions, and reserving devices while idle.

## Done when

- No command establishes a fresh mainloop/core/registry: repeated listing reuses
  the running session (no second global init/connect).
- The listed device surface is unchanged from before the refactor.
- Creating and removing a loopback node on a running daemon updates the cached
  snapshot and fires a change notification, without a new connection.
- A re-plugged loopback (new node id) still resolves to the same stable key.
- `cargo test` passes, including the existing CLI/command-boundary checks with the
  fake hooks intact.

## Requirement confirmation

Confirmed by the user before implementation:
- Scope is the foundation only: one long-lived session per client, cached device
  snapshot from graph add/remove events, stable `Device` key, streams routed
  through the shared session core. Live in-flight reconnection of a running take
  is out of scope and a separate follow-up.
- Session is a process-global lazy singleton inside `audio-io`, keeping the
  existing static query API (`CarmaEngine::list_devices`, find-* ) working.
- All PipeWire objects stay confined to the session's worker thread; callers only
  message the Arc handle and never touch pw types directly.
- Scale does not matter; fake hooks stay on the read path.
- Verification: fake-hook tests cover the read path; one real-daemon test proves
  events + stable-key rebinding; `cargo test` (`checks`) must pass.