# Directions

Working roadmap toward the headless-DAW vision, decided in conversation:

- `carma daemon` owns the engine; `carma send` is transient actions only; `carma config set` is the
  only persistence path. Document vs episode: project.json holds user intent, the daemon holds the present.
- Bi-directional JSONL socket (Unix socket, WebSocket later) for any client: py/js/TUI/web.
- No AI-assisted music creation; the frontend is user-built and swappable — the engine stays UI-free.

Neither approved features nor tickets — the trace for a future planning session, in build order.

## 1. Daemon the engine

- `carma daemon`: long-lived process owning one `CarmaEngine` plus its project context; signal
  handling moves out of the per-invocation CLI flow.
- Control socket at `$XDG_RUNTIME_DIR/carma/<slug>.sock`, JSONL envelope `{v, id, type, cmd}`;
  responses echo `id`; sync errors as `err` responses.
- Event stream, per-connection opt-in subscribe: `state`, `position` (throttled 10–30 Hz), `hotplug`,
  `error`. Async failures (disk full, device open) surface as `event:error`, not eprintln.
- `carma send <cmd>` thin client and `carma status` snapshot command; both fail fast without a daemon.
- Transport position, current take, and any trips live in daemon memory — never in project.json.
- Existing `record` and `metronome` subcommands keep working as-is in parallel.

## 2. Live document application (the backlog epic lands)

- Watch project.json (mtime poll or `notify`); marshal changes into engine shared state at quantum
  boundaries.
- Volatile key whitelist — tempo, meter, output route, armed inputs — live-applied on `config set`;
  everything else applies at next take plan.
- Rebase the `ClickLine` mid-take on bpm/meter change so change points land on the current beat (the
  hard part the backlog flagged).
- Sink swap semantics: queued clicks drain to the old sink; then swap at a boundary.
- The daemon never writes the document itself; `config set` remains the single persistence path (sole exception: automation capture, epic 5).

## 3. Transport state machine

- `play`/`pause`/`stop`/`record` as daemon states: idle → count-off → recording; `record` during
  playback cancels the count-off.
- Frame-position clock exposed via `status` and `position` events.
- `send move` with absolute frame or musical position (`3.2.1`) resolved through the tempo map in the
  daemon, never in the client.
- Bar-boundary stop semantics (already in the metronome) generalized to the transport.
- One authority for state; all frontends are dumb clients of it.

## 4. Tracks and loops playback from project.json

- New `PlaybackSource` impl: audio-file (WAV-first) playback of tracks and loops, streamed into the
  sink alongside click lines.
- project.json gains a tracks/clips/loops schema: file path, start frame or musical position, loop
  region, per-line gain, route.
- Seamless loop continuation at region boundaries within a block; loop playback independent of the
  current transport position.
- Multi-line mixing via the existing playback list; per-line gain into the shared `OutputSink`.
- Tracks re-read from the live document at quantum boundaries, so playback reflects live edits
  (wheels from epic 2).
- Fake source/sink parity so loop playback and the whole timeline are testable headless (the
  `CARMA_DEVICES=fake` pattern).

## 5. Automation: capture, store, apply

- Automation curves per track/parameter (gain, pan, route; later plugin params), stored in
  project.json as part of the timeline — a regular, inspectable document member.
- Capture: real-time recording of parameter changes during a take (episode data), committed to
  the document at stop — the one sanctioned session write-back.
- Playback: curves applied live through the epic-2 live-apply machinery at quantum boundaries;
  automation is just another volatile document member.
- Decide the document/episode wrinkle explicitly: who writes curves (daemon write-back vs a
  commit-style command) — the exception to "config set is the only persistence path".
- The engine only records and applies; curve editing/freehand is a frontend concern.

## 6. Offline render and stems

- `carma render`: render the timeline non-realtime to WAV — same engine path as live playback.
- Stems: one file per track plus a mixdown; deterministic per frame from (document, clock).
- First headless-DAW feature that needs no live device; reproducible in tests.
- Dogfoodable anywhere with no Scarlett attached.

## 7. Frontend proof and protocol hardening

- CLI stays the reference frontend; build a second frontend (TUI or external web/JS) vibe-coded
  against the protocol in a day — the thesis test.
- Harden the protocol from real client use: documented error codes, one doc entry per message, the
  JSONL readline pattern as reference py/js snippets.
- Versioning envelope (top-level `v`) survives breaking changes.
- Acceptance gate: record a real take with the Scarlett through daemon + a non-CLI frontend, daily.
