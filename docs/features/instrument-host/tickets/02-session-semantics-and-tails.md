---
id: "02"
title: "Stateful session semantics: sequential passes, move restart, tails"
kind: AFK
blocked_by: ["01"]
touches: [engine, audio-io, protocol, synth]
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
- Format seam so a later plugin backend (VST3 or another) lands as a host-only diff: the host's `ClapSession` becomes a small `Session` trait (`load`, `render_window`) in `synth::host`, with the per-window note-on/off computation extracted into a format-neutral function both formats reuse; `start_session` dispatches on the registry's `format` value (a factory) instead of matching the `"clap"` literal; and the engine's `resolve_track_instrument` (crates/engine/src/midi.rs) stops validating the format vocabulary — the host owns it, the engine only checks the reference resolves, leaving a later VST3 entry `"vst3"` accepted by plan and host alike. VST3 itself is out of scope; this is the abstraction that makes it cheap.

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

Offline render padding (the render epic consumes the tail later); snapshot/restore of plugin state across jumps; latency compensation; parameter automation; the VST3 (or any non-CLAP) backend itself.

## Done when

- A synthetic stateful test instrument proves: `move` mid-playback resets its visible state and plays from the target; a loop lap feeds the content through the instrument again; `pause` blocks further processing; resume continues at the frozen position.
- A tail-reporting synthetic instrument: the midi line rings exactly `tail` frames past the last note, then silence.
- The tone double still byte-matches the fast path under `move` and loop folds (no regression in pure-window behavior).
- Scenario titles: move restarts a stateful pass from the target; move leaves the tone double jumping as today; pause freezes/resumes host processing; loop laps replay content per lap; a line rings for the reported tail then stops; stop cuts mid-tail without changing the take WAV; a session renders through the `Session` trait with the shared note-event function, and a hypothetical second format needs no engine or protocol change.

## Requirement confirmation (conversation, 2026-12-18)

- **Tape model**: session windows feed the host in arrival order; the plugin keeps its memory between windows until a restart. A session exists only for lines bound to a registry instrument; the tone double stays pure-window.
- **`move` restarts the pass**: the engine's `jump_playback` flags a transport-session restart; the twin re-sends `session start` and the host (re)loads the instrument fresh — a repeated `start` for the same id is no longer a no-op. Playback continues from the target with clean state. The tone double keeps jump-without-reset (pure, no memory).
- **Loop laps keep memory**: a lap wrap does not reset the plugin; the lap's notes replay through the same session (a delay tail from a lap's last note rings into the next lap's first note). No restart on wraps — the wrap is just another window feed.
- **Pause**: engine-side freeze with a 0.05 s (2400-frame) fade-out rendered by the playback worker, then total freeze — deviation accepted from the ticket's literal "pause blocks further processing" (now: pause fades out, then blocks; the synthetic freeze test asserts the freeze holds after the fade). Takes keep hard stop; the take WAV is unchanged. Resume continues from the frozen position (the clock advanced through the fade).
- **Tail**: every session window reply carries the plugin's remaining ring (frames); the midi line keeps feeding windows past its content until the reported tail is 0, then silence. Infinite tail rings until stop. Instruments without the tail extension report 0 → today's behavior.
- **Loop-seam feeding**: clip content sticking past a section's end keeps today's slice+fold two-window structure fed to the session in ascending order; the plugin's clock runs double-speed in the fold zone (documented cost, invisible to the synthetic instruments).
- **Load latency**: a session-start handshake gets its own generous wait (60 s) so a slow/ heavy plugin load is not mistaken for a dead host; the 2 s window render timeout stays. Cost of a `move` with a heavy instrument = one reload (per-move pause up to load time); snapshot/restore across jumps stays out of scope.
- **Synthetic instruments** (new crates): a state counter whose output encodes the cumulative note-on count (amplitude scales with count; a restart resets it), and a 0.1 s delay plugin (the note repeats once, 4800 frames later, at reduced gain) reporting a 4800-frame tail via the CLAP tail extension.
- **Format seam** (from the 01 grill, editing this ticket): `ClapSession` becomes a `Session` trait (`load` via a format factory, `render_window` returning the remaining tail) in `synth::host`; the per-window note-on/off computation is extracted into a format-neutral function; `start_session` dispatches on the registry's `format`; the engine's `resolve_track_instrument` stops validating the format vocabulary (the host owns it). VST3 itself stays out of scope.
- **Refused starts park at the transport** (review fix): a host `start` refusal (unsupported format, unloadable plugin) parks the instrument id in the twin — one announcement, then silence — instead of the dead-host cycle of dropping the connection, respawning the synth and re-refusing every window. A move-restart or a fresh host connection clears the park and retries once.