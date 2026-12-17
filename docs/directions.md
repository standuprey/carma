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
Closed epics: `history.md`.

## 1. Instruments and plugin host (new)

The instrument layer today is a stub pair, unproven by any musical product: the in-process
`ToneInstrument` (the "tone double", a sine beeper — the deterministic headless voice) and the
`carma synth` process serving the same voice over the midi socket's window-server protocol
(`{position, frames, notes}` → window audio). The seam contract is a pure function of (notes,
window position); that purity is what makes loop folding and `move` jumps render any window on
demand, and offline rendering deterministic.

Reference for a real instrument layer: standard plugin formats. CLAP (MIT, modern C ABI, Rust
host bindings `clack`) is the recommended target; LV2 is the established Linux standard with
the largest free instrument library but a cruftier C API and heavier hosting; VST3 has the
largest commercial library but Steinberg licensing friction; AU is macOS-only. Decided in
conversation: nothing is committed yet — the epic opens with a decision spike comparing the
three on licensing, Rust hosting maturity and offline/state semantics.

The contract friction is the design content: plugins are stateful and event-streamed (tails,
LFOs, delay lines), not pure window functions. A stateful host forces sequential rendering —
offline render is one linear pass like a DAW export, a loop replays its content through the
plugin per lap (deterministic, fixed lap count), and a live `move` into the middle of a
stateful pass must restart or be refused (a documented limitation). The seam survives as the
engine-facing boundary; midi lines drive a host session instead of calling a pure function.

Planned shape (confirmed by the spike and the plan):

- Decision spike first: CLAP vs LV2 vs VST3 host for a headless Linux engine.
- Host seam: the plugin host (in-process, or a process like today's synth) behind the
  audio/midi seam; midi lines onto it; live and offline determinism semantics settled.
- Tail handling: a stateful instrument rings past its last note; the seam must answer how much
  tail remains (offline render later needs it), and loops must ring across their seam.
- The tone double is retracted behind the host as the built-in test instrument.
- Midi input is untouched: `vkey`, notes-only takes and their document surface stay as is.

## 2. Offline render and stems

`carma import` already decodes mp3/ogg/flac/aiff into `media/` as 48 kHz 24-bit WAV and
registers sources; the engine renders clips into a sink on wall clock, deterministically from
(document, clock). Nothing offline exists yet. The shape was decided in conversation:

- `carma render`: stand-alone CLI (no daemon, no device, no socket — it reads project.json
  directly like `carma import`) that renders the timeline non-realtime to files and exits.
- Mixdown + stems in one invocation: the mixdown named after the project folder (the folder
  holding project.json), one stem file per track with clips by track name, into
  `--output-dir` (default `<project>/render/`), deterministic names, existing files
  overwritten, no timestamps.
- Bus submix node (a real mixing-model change): today bus gain/pan/mute/automation folds into
  every clip's line and, being linear, the sums distribute — the current engine already
  computes "sum tracks, then apply bus" sample-identically. The submix node adds the missing
  *place*: stems become pre-bus per-track prints (track automation only) so Σ stems ≡ mixdown
  byte-exact, and non-linear bus processing (plugin inserts and effects) has a node to hang
  off later. The node reworks the core mix path (playback, take monitor, live `send autom`,
  replan); the audible change is zero today — the structure is the point — so the hardware
  run sheets for the touched live paths are re-run.
- Formats: `--format wav|ogg|mp3` (default wav, 48 kHz 24-bit; encoder defaults, no knobs);
  applies to the mixdown and every stem.
- Range: `--from <bar.beat[.subdiv]|frame>` defaults to `playback.start.audio` else 0;
  `--to` or `--bars` optional; with no end, render to the natural content end (max over audio
  clip ends and midi clip beat-ends resolved via the grid); a forever-loop in the range with
  no explicit end errors with a hint; an empty range errors; a clipless project with an
  explicit range renders silence.
- The metronome click never enters any render output.
- MIDI tracks render through the instrument seam (the tone double today); the driver walks
  positions in ascending order, so the stateful plugin host of epic 1 drops in behind the
  seam without touching the driver.
- Deterministic per frame from (document, clock): reruns are byte-identical; the mixdown
  byte-equals the fake-sink live playback path for the same range; Σ stems ≡ mixdown is
  asserted with a concrete numeric bound. First headless-DAW feature needing no live device;
  reproducible in tests; dogfoodable anywhere with no Scarlett attached.
- Scale: bounded, headless, deterministic; the only growth axis is output file size; write
  errors abort with the take path's cleanup behavior.

## 3. Frontend proof and protocol hardening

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
