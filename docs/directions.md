# Directions

Working roadmap toward the headless-DAW vision, decided in conversation:

- `carma daemon` owns the engine; `carma send` is transient actions only; `carma config set` is the
  only persistence path. Document vs episode: project.json holds user intent, the daemon holds the present.
- Bi-directional JSONL socket (Unix socket, WebSocket later) for any client: py/js/TUI/web.
- No AI-assisted music creation; the frontend is user-built and swappable — the engine stays UI-free.

Neither approved features nor tickets — the trace for a future planning session, in build order.
What already ships is noted per epic as "present", so a planning session plans only the delta.
Closed epics: `history.md`; per-epic detail (spec, tickets, verification) lives in `docs/features/<slug>/`.

## 1. Transport state machine

Present: `play`/`record`/`stop` are daemon commands over one active-session slot (Recording vs
Playing; a second session is refused); `status` snapshot and `state`/`position` events (~20 Hz)
stream from the daemon, which is the one authority — frontends are dumb clients of it. The clock is
a passive frame counter (`clock::FrameClock`), the only position source.

Remaining:

- `pause`/`resume` on the active session — today there is nothing but `stop`.
- Count-off as a transport state. It exists only as take pre-roll (`metronome.count_off_bars`,
  counted in the session clock); there is no idle → count-off → recording transition, and the
  planned "`record` during count-off cancels it" doesn't exist — a busy daemon refuses outright.
- `send move` with absolute frame or musical position (`3.2.1`) resolved through the tempo map in
  the daemon, never in the client.
- Bar-boundary stop semantics generalized from the metronome (which already has `end_frame_of_bars`
  via `carma metronome --bars`) to the transport; today a `send stop` lands wherever it happens to be.

## 2. Automation: capture, store, apply

Nothing implemented yet. The live-apply machinery from the closed live-document epic (see
`history.md`) is the hook: a `config` notify rides the whitelisted-key path (`tempo`, `meter`,
`tracks`, `playback`, `buses`) into shared state at quantum boundaries.

- Automation curves per track/parameter (gain, pan, route; later plugin params), stored in
  project.json as part of the timeline — a regular, inspectable document member.
- Capture: real-time recording of parameter changes during a take (episode data), committed to
  the document at stop — the one sanctioned session write-back.
- Playback: curves applied live through that live-apply machinery at quantum boundaries; automation
  is just another volatile document member.
- Decide the document/episode wrinkle explicitly: who writes curves (daemon write-back vs a
  commit-style command) — the exception to "config set is the only persistence path".
- The engine only records and applies; curve editing/freehand is a frontend concern.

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
