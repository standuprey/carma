---
id: "00"
title: Pause and resume a playback session with send pause
kind: AFK
blocked_by: []
touches: [engine, daemon, protocol, cli]
verify: cli
unsafe_with: []
---

## Outcome
`carma send pause` freezes a live playback session: state becomes `paused`, the session clock and
the render worker stop advancing, and `carma send play` unpauses from exactly that position. Only
playback can pause; a `pause` while idle, recording, or in count-off is refused.

## Scope
- Engine: a `pause` flag the playback worker checks alongside `playing`: while paused it stops
  rendering and advancing the clock, but the worker stays alive on its handle; clearing it resumes
  from the frozen position.
- `pause` refused when no playback session is active; a second `pause` while already paused is a
  no-op.
- `play` while paused unpauses; there is no separate `resume` command.
- Daemon: `send pause` command, `paused` state value in `status` and the `state` event; position
  keeps broadcasting the frozen `session_frames`. `stop` still works while paused and ends the
  session at the paused position.
- CLI: `carma send pause`; `play`-as-resume needs no new CLI path (existing `send play`).

## Example
```text
carma send play        # state: playing, position advances
carma send pause       # state: paused, position frozen at F
carma status           # { state: "paused", position: F, take: null }  (F stays)
carma send play        # state: playing, position continues from F
carma send pause       # while idle -> error; while a take runs -> error "already recording"
```

## Requirement confirmation
Confirmed in session: `send play` while paused resumes the session and broadcasts `state: playing`
again (`playing → paused → playing`); only a paused session is resumed — an actively playing
session still refuses a second `play` (`already playing`), unchanged. No protocol enum change: the
`state` event value is free-form and the `state` event name already exists.

## Out of scope
- `move` / playhead cues (ticket 02).
- Count-off as a transport state (ticket 01).
- Pausing a recording take; a take stays linear.

## Done when
1. Headless (`CARMA_CAPTURE=fake`): a playback session reports `playing`, then `paused` after
   `send pause`; `status` keeps `position` frozen at the pause frame over successive samples.
2. `carma send play` after a pause resumes from the same frame (position grows, not reset).
3. A paused session's `position` events continue to broadcast the frozen value to subscribers.
4. `send stop` while paused ends the session cleanly (`idle`).
5. `send pause` while idle or during a take/count-off returns an error and changes nothing.
6. fmt + `cargo test` green.