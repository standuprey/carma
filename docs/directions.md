# Directions

Working roadmap toward the headless-DAW vision, decided in conversation:

- `carma daemon` owns the engine; `carma send` is transient actions only; `carma config set` is the
  only persistence path. Document vs episode: project.json holds user intent, the daemon holds the present.
- Bi-directional JSONL socket (Unix socket, WebSocket later) for any client: py/js/TUI/web.
- No AI-assisted music creation; the frontend is user-built and swappable — the engine stays UI-free.

Neither approved features nor tickets — the trace for a future planning session, in build order.
What already ships is noted per epic as "present", so a planning session plans only the delta.
Closed epics: `history.md`; per-epic detail (spec, tickets, verification) lives in `docs/features/<slug>/`.

## 1. Automation: capture, store, apply

Nothing implemented yet. The live-apply machinery from the closed live-document epic (see
`history.md`) is the hook: a `config` notify rides the whitelisted-key path (`tempo`, `meter`,
`tracks`, `playback`, `buses`) into shared state at quantum boundaries.

- Automation curves per track/parameter (gain, pan, route; later plugin params), stored in
  project.json as part of the timeline — a regular, inspectable document member.
- Capture: real-time recording of parameter changes during a take (episode data), committed to
  the document at stop — the one sanctioned session write-back.
- Capture sources: one inlet for now — any frontend sends `carma send autom <tracks|buses>.<id>.<gain|pan> <value>`
  into the daemon, which timestamps it on the session clock and buffers it until stop. MIDI input
  comes later as a bridge client reading a MIDI port and emitting `send autom` (no daemon change;
  the Scarlett Solo has no MIDI ports, so hardware is untestable here anyway).
- Playback: curves applied live through that live-apply machinery at quantum boundaries; automation
  is just another volatile document member.
- Decide the document/episode wrinkle explicitly: who writes curves (daemon write-back vs a
  commit-style command) — the exception to "config set is the only persistence path".
- The engine only records and applies; curve editing/freehand is a frontend concern.

## 2. MIDI tracks and virtual keyboard

Nothing MIDI exists yet: tracks are audio-only, input is by audio port, and the clock speaks
audio frames. The protocol shell (v1 JSONL, `subscribe` events) and the track/channel surface
are in place as the hook.

- MIDI tracks: `"type": "midi"` alongside `"audio"`, holding note clips (pitch, velocity, gate)
  positioned in the timeline; notes travel the same live-apply path as automation curves at
  quantum boundaries. Sync resolution (beats vs audio frames) needs an explicit decision.
- Note input path: a note-event command/event pair on the JSONL socket; recorded note-ons/offs
  land in a take (episode data) and commit to the document at stop — reusing the
  document/episode wrinkle from epic 1.
- Virtual keyboard: a client that maps computer keys to notes (octave shift, velocity, gate),
  speaking the same protocol — a frontend, not engine UI; the engine stays UI-free. Doubles as
  proof the protocol carries timed input.
- Audible result: decide whether a minimal internal tone renderer ships for midi playback or
  notes route to an external soft-synth sink; keep that behind the audio/midi I/O seam.
- Verification: with no Scarlett attached, record a take with the virtual keyboard against the
  metronome into a midi track, octave-shift it, play back — reproducible in tests like offline
  render.

## 3. Offline render and stems

`carma import` already decodes mp3/ogg/flac/aiff into `media/` as 48 kHz 24-bit WAV and registers
sources; the engine renders clips into a sink on wall clock, deterministically from (document,
clock). Nothing offline exists yet.

- `carma render`: render the timeline non-realtime to WAV — same engine path as live playback.
- Stems: one file per track plus a mixdown; deterministic per frame from (document, clock).
- First headless-DAW feature that needs no live device; reproducible in tests.
- Dogfoodable anywhere with no Scarlett attached.

## 4. Frontend proof and protocol hardening

The CLI is the only frontend. The protocol shell is in place: versioned v1 JSONL envelope
(`{v, id, type, cmd}`), `subscribe` with known event names (`state`, `position`, `error`,
`hotplug`, `config`, `reload`), sync `err` responses echoing `id`; contract docs in
`crates/protocol`. Scarlett run sheets live under `docs/tests/` numbered by epic (01 project-metronome, 02 daemon, 03 tracks-playback, 04 live-document-application, 05 transport-state-machine).

Remaining:

- Build a second frontend (TUI or external web/JS) vibe-coded against the protocol in a day — the
  thesis test. CLI stays the reference frontend.
- Harden the protocol from real client use: documented error codes (today errors are free-form
  strings), one doc entry per message, the JSONL readline pattern as reference py/js snippets.
- Acceptance gate: record a real take with the Scarlett through daemon + a non-CLI frontend, daily.
