# Directions

Working roadmap toward the headless-DAW vision, decided in conversation:

- `carma daemon` owns the engine; `carma send` is transient actions only; `carma config set` is the
  only persistence path. Document vs episode: project.json holds user intent, the daemon holds the present.
- Bi-directional JSONL socket (Unix socket, WebSocket later) for any client: py/js/TUI/web.
- No AI-assisted music creation; the frontend is user-built and swappable — the engine stays UI-free.
- Timeline positions carry explicit units, decided in conversation: musical objects (curves,
  the click, midi notes) reposition in fractional beats resolved per plan and relocate with
  tempo; sample-locked objects (audio clips, `playback.start`) stay on the tick grid and do
  not. Not every position becomes fractional beats — audio needs wall-clock anchoring. The
  debt is the boundary: `playback.loops`, `playback.start` and `move` are sample-unit only,
  so a musical object inside a loop drifts on a tempo change while audio clips stay put;
  musical alternatives for those keys are a follow-up, first flagged by midi loops.

Neither approved features nor tickets — the trace for a future planning session, in build order.
What already ships is noted per epic as "present", so a planning session plans only the delta.
Closed epics: `history.md`; per-epic detail (spec, tickets, verification) lives in `docs/features/<slug>/`.

## 1. Offline render and stems

`carma import` already decodes mp3/ogg/flac/aiff into `media/` as 48 kHz 24-bit WAV and registers
sources; the engine renders clips into a sink on wall clock, deterministically from (document,
clock). Nothing offline exists yet.

- `carma render`: render the timeline non-realtime to WAV — same engine path as live playback.
- Stems: one file per track plus a mixdown; deterministic per frame from (document, clock).
- First headless-DAW feature that needs no live device; reproducible in tests.
- Dogfoodable anywhere with no Scarlett attached.

## 2. Frontend proof and protocol hardening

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
