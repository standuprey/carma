## 2. Project history

The document is the only durable state and every writer (`config set`, `import`, `create *-track`,
`instrument add`, the take's source+clip write-back, automation/midi merges) rewrites project.json
atomically under the project lock. Later epics mutate the document more (sampler adds an
instrument entry, hum-to-midi adds midi clips); versioning is cheap insurance taken before that.

- Every project.json write archives the pre-write version verbatim (the file's existing bytes) into
  `<project>/history/project_<timestamp>.json` (filesystem-safe `YYYY-MM-DDTHH-MM-SS`), captured
  inside `FileConfig::save()` under the same project lock as every other writer, before the atomic
  rename — no file watcher, never a daemon concern, the daemon never writes. `create`'s initial
  write has no pre-write state and archives nothing.
- 5 s debounce: a burst of saves within 5 s produces one snapshot — the version before the burst
  (archive only if the last archive is ≥5 s old). Debounce state survives separate CLI invocations
  via a marker file in the history folder, not process memory. A same-second filename collision
  skips identical duplicate bytes and otherwise advances to the next free second; snapshots are
  never overwritten.
- Undo/redo and restore: a sidecar `history/state.json` (atomic under the project lock) holds the
  undo and redo stacks of snapshot filenames; `project.json` carries no pointer. `carma history
  restore <ts>`, `history undo` and `history redo` flush the unarchived live state to a snapshot
  first so any swap is reversible, then write the target state. `restore` pushes the pre-restore
  state onto undo and clears redo; any new document write after an undo clears redo and deletes the
  redo-branch snapshot files — one linear chain, no tree. Undo granularity is one snapshot (a
  save burst is one step). `history list` prints a JSON array of timestamps ascending; `restore`
  prints `restored <ts>`; empty undo/redo and unknown timestamps fail cleanly.
- Active sessions: before any history state swap, if a daemon is reachable with a `count-off`,
  `recording`, `playing` or `paused` session, send `stop`; a failed stop aborts without touching
  project.json, while no daemon or an idle daemon proceeds.
- Pruning: keep the last `history.limit` snapshots (default 100, a project.json member,
  `0` = keep all, configurable via `config set history.limit`), read from the document being
  saved so `config set history.limit N` prunes immediately; missing or invalid values mean 100.
  `carma create` scaffolds `history.limit` 100. Pruning removes only the oldest snapshots, never
  the marker or state file.
- Scale: does not matter — snapshots are small, count-bounded, and single-user lock-serialized.
- Review and handover: a closing ticket reviews the whole epic (snapshot save path, state sidecar,
  restore/undo/redo, redo invalidation, daemon stop path) and ships a short manual CLI run sheet
  `docs/tests/10-project-history.md`; no hardware run sheet or audio device path.
- Verification: headless automated tests plus the short CLI run sheet; every writer archives the
  pre-write version, a rapid burst archives once, a restored snapshot byte-equals the archived
  content, undo/redo round-trip and new-write redo invalidation, pruning and the history CLI
  surface including the active-session stop path.

## 3. System audio capture (monitor)

Records whatever plays out of a chosen output — YouTube, Spotify, YouTube Music — on the
existing take path, by exposing an output device's *monitor* port as a capture input. On
PipeWire this is the sink's monitor source (`alsa_output.<id>.monitor`); every app that plays
through a sink is captured by that sink's monitor. No new recording machinery — the engine
already captures any selected input port, input-only.

- `carma devices` lists monitor ports as a distinct kind (`system: <sink name> (monitor)`),
  enumerated through the audio-io seam like any input: PipeWire surfaces sink monitor
  sources; the fake surface gains a "Fake Speakers monitor" capture port fed by the fake
  sink's rendered stream, alongside the sine capture and the existing second fake output.
- `send record -p <monitor id>` / `carma record -p` select a monitor like any input port;
  the take WAV stays input-only (no click, no bed, ever — unchanged take semantics).
- Convention, decided in conversation: a monitor captures everything routed to *that* sink —
  if carma's own playback shares the sink, the WAV holds the whole mix (a clipless take's
  click routes through `metronome.output.port` and lands in the monitor too). The epic
  documents the routing for clean external capture (carma output on a separate sink, or a
  clipless take with the click routed away) instead of building new routing machinery — no
  virtual-sink/loopback module.
- Deterministic proof, same idea as epic 2's Σ stems ≡ mixdown: play a project to "Fake
  Speakers", record the fake monitor, assert the take WAV equals the fake sink's rendered
  stream byte-exact.
- HITL run sheet `docs/tests/09-system-capture.md`: browser playing through the Scarlett
  sink, `record -p <monitor>`, the WAV is the external audio; a second run with the click
  routed to the same sink shows the WAV contains the click — documented behavior, not a bug.
- Boundaries: no monitoring/headphone return path (the app hears itself through the sink;
  returning the capture is feedback); "capture whatever is playing regardless of sink" (a
  virtual sink following the default) is out of scope; ALSA-direct-to-hardware apps are
  outside PipeWire's monitor surface and out of scope.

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

The prompting epic's assistant is a mode of this frontend, not a new binary.

## 5. carma wav: waveform editor

A stand-alone CLI (no daemon, no device — like `carma import` and `carma render`) for waveform
editing, and the document that defines the LLM contract.

- `carma wav apply <src> <dst> <ops.json>` — a deterministic single pass over a new output
  file; never edits in place. `<src>` may itself be the output of a prior apply, so edits chain.
- Op language over sample-frame regions: each op is `{op, region, params}` where a region is
  `{start, end}` in frames or `ref: <name>` pointing at a prior op's named output. Any op may
  carry a `name`, making its result addressable — ops compose, results feed results (the
  morphing power), no intermediate temp files.
- v1 op set: `normalize`, `gain`, `fade`, `trim`, `reverse`, `slice`, `pitch-shift`,
  `time-stretch`, `mix`, `replace`, plus `fn` — a per-sample expression over a region,
  deterministic and bounded, the sample-level surgery primitive (LLM-authored the way
  generated fixtures are: a formula, never a literal value list). Boundary: every op is
  deterministic given (src, ops document) — reruns are byte-identical, malformed ops error
  naming the op index, writes are atomic like `config set`.
- Generation vs editing are not symmetric: a generated file's formula is its own source of
  truth, while editing existing recorded audio is perception-blind to the LLM — the
  high-level ops (pitch-shift, time-stretch, mix) carry the perception, the LLM composes
  them and confirms by ear on the rerun.
- The ops.json document is the LLM contract: designed to be generated by a model, verified by
  rerun byte-identity, and the prompting epic's assistant shells out to it. Nothing AI-shaped inside the tool.

## 6. carma sampler

Slices a wav into individual sounds and maps them onto a playable instrument — built as the
second in-repo CLAP instrument, not a native voice.

- The sampler is a CLAP instrument on the same `clack` bindings as the instruments epic's tone-clap test,
  registered through the `instruments[]` registry (`instruments[]`, `channel.instrument`) like any
  plugin: no parallel native path, it drops into the host seam, and it's LLM-addressable
  through the document.
- Slicing authoring: automatic transient detection proposes slice points; the user moves and
  deletes them before committing. Every cut is click-free — it lands on the nearest zero
  crossing or gets a short (ms-order) fade at the boundary, per slice.
- The slice map and keymap are the instrument's state: structured JSON in the document (an
  extension of the registry entry), handed to the plugin at activate — `config set`-able,
  applied at the next plan like the registry, never an opaque plugin blob.
- Output: slice boundaries + the instrument entry; sliced audio may be written to `media/` as
  sources so the wav editor can further process them.

## 7. Hum to midi

- Offline analysis only, monophonic input (a hum): a recorded take or wav in the project is
  analyzed into note events and lands as a midi clip on a target track. No live analysis.
- Notes are quantized before they land — this epic eats the "midi track quantization" misc item.
- Reuses the midi clip surface (history epic 7, MIDI tracks and virtual keyboard) and the pitch DSP groundwork from the wav epic.
- Non-quantized editing and polyphony are explicitly out of scope.

## 8. prompting: the frontend assistant

- A mode of the frontend-proof epic's frontend, not a new binary: reads project state, you prompt an action, it
  runs through the same protocol/CLI surface the UI uses.
- Two modes: `/execute <prompt>` attempts the action directly and asks a clarifying question
  when the intent is ambiguous; otherwise a conversational propose → confirm → run loop. No
  silent side effects.
- The tool surface it drives are the deterministic contracts built earlier: `config set`, wav
  apply, `note`/`autom`, `create`, `render` — no daemon changes, no engine AI.

## 9. Misc backlog (rolling)

No project of its own: items ship as their own small T0/T1s, or move into a natural home in an
earlier epic when one appears. Currently:

- `config set` schema validation: typed checks before the write (e.g. `tempo[0].bpm` must be a
  positive number, track shapes valid) instead of blind JSON-path writes.
- Live waveform event during recording: the daemon streams partial take frames or a probe event
  so a frontend can draw the wave as it records.
- Gain event for midi and audio so the front end can build vu-meter. Any track playing or any active input should emit the event
