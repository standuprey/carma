# History

Closed work, in build order. This is the decision trace for past epics, not a changelog.

## 1. Exploration (pre-epic)

Before the epic roadmap existed, in one project file surface and one recorder:

- v0-recorder (2026-11, T2): Rust workspace, PipeWire behind `audio-io`, passive clock,
  ring-stream + control channel, engine facade, 24-bit WAV stereo.
- v1-project-metronome (2026-11, T2): project file surface (`create`, `devices`, JSON
  `config get-set`), sample-accurate metronome routed to a project output port during record,
  per-beat indicator; `record -d` dropped.
- v1-metronome-tempo-meter (2026-12, T0): click follows the full `tempo[]` / `meter[]` maps —
  tempo steps at `at.beats` boundaries, meter at `at.beats` redefines the downbeat; maps sorted
  ascending or fail fast; `--bpm` forces constant tempo and ignores the maps.
- pipewire-session (2026-12, T0): `audio-io` owns one long-lived PipeWire session on a worker
  thread, with an event-driven cached device snapshot and a stable `Device` key; the engine
  routes through it.

## 2. Daemon the engine (closed 2026-12-10)

Everything runs through one long-lived process and a socket; the CLI becomes a thin client.

- `carma daemon` owns a `CarmaEngine` plus its project context; signal handling moved out of the
  per-invocation CLI flow.
- JSONL control socket at `$XDG_RUNTIME_DIR/carma/<slug>.sock`; envelope `{v, id, type, cmd}`,
  responses echo `id`, sync errors as `err` responses.
- Event stream, per-connection opt-in subscribe: `state`, `position` (~20 Hz), `hotplug`,
  `error`; async failures surface as `event:error`, not eprintln.
- `carma send <cmd>` thin client and `carma status` snapshot command; both fail fast without a daemon.
- Transport position, current take, and any trips live in daemon memory — never in project.json.
- Existing `record` and `metronome` subcommands keep working in parallel.
- Useful operational facts: `config set` writes JSON paths (`tempo[0].bpm`), bare non-JSON values
  as strings; `send record -p <port>` selects the captured input port. Scarlett verification
  procedure: `docs/tests/02-daemon.md`.

## 3. Tracks and loops playback (closed 2026-12-12)

Track/clip playback from project.json, with seamless loop regions, run through the daemon session
slot (the metronome's click line coexists as the shared clock/aligned lines).

- Document track surface on the audio-tick grid: `sources`/`tracks`/`buses`/`playback` with
  `ticks_per_second` 282240000 and `subdivisions_per_quarter_note` 960; `create` scaffolds it
  empty with a Master bus routed to the first output port.
- `carma import` decodes mp3/ogg/flac/aiff and converts audio into `media/` as 48 kHz 24-bit WAV,
  registering each as a source; a wav crate split from the import crate.
- `carma send play` renders clips into the output sink on wall clock; `playback.loops` regions
  cycle forever or an integer repeat count, wrapped seamlessly (a window crossing the section end
  plays the tail then the head in one contiguous block, no gap, silence or drift), and
  status/position report the folded cycling position; takes stay linear.
- Recording mixes the click line and loop bed into the take while the WAV captures input only;
  live position events and `send stop` end the session cleanly.
- Fake surface (`CARMA_DEVICES=fake` / `CARMA_CAPTURE=fake`) keeps loop playback and the whole
  timeline testable headless.
- Scarlett run sheet verifies: seamless loop wrap with no seam click, instant repeat play, take
  mixing with an input-only WAV, clean idle stop.

## 4. Live document application (closed 2026-12-13)

`config set` stays the only persistence path, but a whitelisted write now notifies the daemon and
re-plans the running engine at a quantum boundary. Note the deltas from the original epic brief: no
file watcher (a `send reload` fallback instead), and "armed inputs" never became a live key — capture
input stays per `send record -p`.

- `carma config set <key>` writes `project.json` exactly as before, then sends a `config <key>` notify
  over the control socket when a daemon is up; no daemon is not an error. Confirmations (applied vs
  staged) are both sync responses and broadcast `config` events.
- The daemon owns the whitelist: document top-level segments `tempo`, `meter`, `tracks`, `playback`,
  `buses` apply live at the next boundary; anything else is acked `staged`. `carma send reload`
  re-opens/validates the document and applies the live keys (the manual fallback for hand-edited
  files; errs on invalid JSON).
- Tempo/meter change rebases the click line mid-take from the change frame: the played grid stays
  byte-identical up to the currently-sounding beat and continues from it at the new value; a faster
  new tempo slides the anchor forward so no beat is ever doubled or skipped. Recorded take audio is
  untouched. `send play` sessions carry no click line and are unaffected.
- Track/clip/gain/`playback.loops` edits re-resolve the running playback plan and the take's
  click+clip bed at a boundary, swapped atomically under the render workers' `playback` mutex: a
  removed clip stops, a gain change is audible within one quantum, a loop-region edit folds remapped
  at the next seam (no seam-preserving anchor; a mid-lap jump is accepted), the take bed resumes with
  no gap or seam click. `playback.start` takes effect at the next `send play` only.
- Output route / bus edits drain in-flight quanta to the current sink, then swap at the boundary. A
  take's sink follows the clip route whenever clips exist (the click rides the same sink);
  `metronome.output.port` stays the routing key only for clipless takes and standalone `carma
  metronome`. Capture input is chosen per `send record -p` and is never a `config set` live target.
- The daemon never writes the document. The fake surface gained a second output device ("Fake
  Speakers"; `carma devices` fake outputs 2 → 3) so a distinct second route resolves headless; a
  Scarlett run sheet (`docs/tests/04-live-document-application.md`) covers the apply semantics on
  hardware (HITL unverified on this machine).
- Housekeeping: the single 2029-line daemon `lib.rs` split into state/transport/conn/dispatch/
  controls/session/events/server; Unix socket code confined under `transport` per the transport-seam
  rule added to AGENTS.md. The tracks-playback epic folded into history as ticket 00.

## 5. Transport state machine (closed 2026-12-13)

Pause/resume for playback, count-off as a real transport state, and a moveable one-shot playhead —
all additive protocol strings, no persistence change. `carma daemon` remains the only authority; the
clock is still a passive frame counter.

- `carma send pause` freezes a live playback session: status/events say `paused`, the session clock
  and render stop advancing (position stays frozen); `carma send play` resumes from exactly the
  frozen position (no separate `resume` command; a second `play` on an active session still
  refuses). `pause` is refused while idle, recording, or in count-off; a second `pause` on an
  already-paused session is a no-op; `stop` still works while paused.
- Count-off is now its own transport state: a take reports `count-off` during the pre-roll
  (`metronome.count_off_bars`) and `recording` only once capture starts. Re-issuing `record`
  mid-count-off restarts the take from frame 0 (the original plan's "record during count-off
  cancels it" became restarts-from-frame-0); `stop` mid-count-off aborts the take and leaves **no
  WAV file** (a normal take's finalized WAV is untouched). Took the count-off win from the busy
  daemon refusing outright.
- `carma send move <pos>` sets the transport position from a musical position (`bar.beat[.subdiv]`,
  resolved through the tempo/meter maps via metronome frame math) or an absolute frame. While idle
  it sets a one-shot transient playhead in daemon memory that the next `send play` starts from
  (`playback.start` and project.json stay unchanged); while playing it jumps the running session to
  that frame and continues (loop folding applies from the new position). `move` is refused while
  recording or in count-off; missing/unparsable positions answer a sync error.
- Scarlett run sheet `docs/tests/05-transport-state-machine.md` covers pause, play-as-resume,
  count-off → recording, `move` idle and mid-playback, and the count-off abort/restart path; the
  earlier sheets were renamed under `docs/tests/` numbered by epic (01–04).
- Verification: `cargo test` 257 passed at the end of the epic (228 → 237 → 257 across tickets),
  fmt + clippy clean per ticket; HITL run of the Scarlett sheet still pending on hardware.
- Delta from the epic brief: "bar-boundary stop semantics" (generalizing the metronome's
  `end_frame_of_bars` stop to the transport, so a `send stop` lands on a bar boundary) was **not**
  implemented and has no ticket — a `send stop` still lands wherever the session happens to be.

## 6. Automation: capture, store, apply (closed 2026-12-16)

Beat-keyed gain/pan curves per track and bus live in project.json's `automation` member and apply
to playback and take monitor mixes at quantum boundaries; `send autom` is the one live control
channel and armed playback is the one sanctioned capture path. Note the deltas from the epic
brief: take-time capture was built (tickets 01–02), then removed wholesale (ticket 04) — a take
never writes automation anymore — and `--automation-only` was retired (ticket 03); MIDI capture
stays deferred (the Scarlett Solo has no MIDI ports, so it was untestable on hardware anyway).

- Document surface: `automation.tracks.<id>.gain|pan` / `automation.buses.<id>.gain|pan` as
  ordered breakpoint arrays `{ at: { beats }, value, intp?: "hold"|"linear" }` (missing `intp` is
  `hold`, malformed points dropped, unknown `intp` falls back to `hold`); reads via
  `FileConfig::automation()`, writes stay on the generic `config set` path.
- Engine application: a curve *replaces* the covered channel's static gain/pan over the whole
  timeline, edge-sustained outside its first/last point (never curve × static, never static on
  top); applied once per quantum at window start with a linear ramp across the window so a change
  glides instead of clicking; parameters without a curve keep their static value. Beat-keyed
  points bind to frames once per session plan through `frame_of_beat` (the same grid machinery
  as the click line), so a tempo/meter change relocates curves with the grid. Takes' automated
  bed clips keep rendering through document curves (only *capture* was removed).
- `carma send autom <tracks|buses>.<id>.<gain|pan> <value>` is the only live control path.
  During a recording take (count-off and recording alike) it is refused outright —
  `take-time automation capture is not supported; use send play --arm-automation` — the WAV stays
  input-only and a take stop merges nothing; a take plan holds no live capture session (static
  bed, like offline render) and `apply_tempo_meter` keeps only its click rebase. On a running
  playback session the value applies live at the next quantum: unarmed passes audition the move
  and discard it at stop, an armed pass (`send play --arm-automation`) gathers the moves into its
  episode.
- Merge at stop: `config::merge_automation_episode` under the shared project lock — points inside
  the performed span (first to last live beat of that curve) replace the old curve, points
  outside stay; consecutive identical points collapse, ≤1-point curves drop, emptied containers
  prune; the merge stages one `config` event per changed curve and announces an `error` without
  failing the stop. A fractional frame→beats lookup (interpolating inside the containing tempo
  segment) keeps sub-beat capture positions.
- Authoring split: `automation` keys deliberately stay out of the live-apply whitelist — a
  `config set automation...` notify answers `staged` and applies at the next plan or `reload`;
  `send autom` is the only live channel. Deviation from the roadmap line "automation is just
  another volatile document member", driven by DAW precedent (performed automation is written
  only when armed, never on document edits). Curve editing/freehand stays a frontend concern.
- Retirements: the `--automation-only` take (ticket 01's input-less capture mode, no WAV and no
  input device) was retired in ticket 03 — the CLI flag, the protocol `automation_only` field and
  the daemon/engine automation-only paths are gone, tests switched to armed playback or a
  fake-input take. Ticket 04 removed the take-time capture machinery itself (`push_automation`,
  the engine's live take session). The shared episode/grid/merge machinery survives through the
  armed-playback path for a future MIDI take capture to reuse.
- Scarlett run sheet `docs/tests/06-automation-capture.md` (numbered per-epic like 01–05):
  Check A take refusals + input-only WAV + no stop merge, Check B curve playback / unarmed
  discard / staged authoring, Check C armed-pass capture + merge, Check D pause/resume clock
  alignment, Check E a mid-take `tempo[0].bpm` click re-grid with the take still refusing. The
  sheet is written and validated against the headless tests; the hardware run is still PENDING
  (human-in-the-loop, the performer was not at the machine when ticket 04 closed) — a hardware
  bug found later becomes a follow-up ticket, never a silent fix.
- Verification: five tickets 00–04; PRs #69–#74 merged, issues #64–#68 closed; `cargo test`
  (workspace) green with fmt + clippy clean per ticket.

## 7. MIDI tracks and virtual keyboard (closed 2026-12-17)

The MIDI surface and its input path, from document content to a sounding
instrument and the authoring that records onto tracks — all with no Scarlett:

- MIDI track surface: `"type": "midi"` tracks alongside audio, with note clips
  (pitch, velocity, beat-fractional gate) on the same live-apply path as
  automation curves; notes bind to frames through the click-grid machinery, so
  a tempo/meter change relocates them with the grid. Audio stays on the
  sample-locked tick grid; midi clips position in fractional beats (the
  roadmap's musical-vs-sample boundary, first decided here).
- Note input: a `note` command/event pair on the JSONL socket; recorded
  note-ons/offs land in a take episode and commit to the document at stop, one
  clip on the target midi track at the take-start beat with in-span
  replacement. The take registers no WAV — it is the notes-input camera only.
- Instrument seam: a `carma synth` process renders voices; the engine emits
  frame-stamped note on/off over a socket channel on the audio/midi I/O seam
  and the synth's audio returns through the engine's mix. The narrow seam (the
  same seam audio uses) keeps instruments swappable and the engine voice-free;
  headless runs get the in-process tone double or a fake midi transport.
- `carma vkey`: a raw-key terminal client mapping computer keys to notes
  (octave shift, velocity, gate = key hold) — a frontend speaking the protocol;
  sends only while a midi take records, echoes every press on its own screen.
- Authoring surface (this epic's close): `carma create midi-track` and `carma
  create audio-track [--source <id>] [--output <bus>]` (a direct document
  write, no daemon — with `--source`, one playable clip at position 0 whose
  length is the source's full frames in ticks; the track routes to the named
  bus or the first one) wire tracks onto a bus, and `carma send record
  --track` records onto them: a midi target starts the notes-only take
  (above); an audio target is today's audio take whose stop — the only
  change to the take path — registers the WAV as a source and appends the
  take's clip in one project-lock critical section, at the take-start
  position (the count-off end in ticks; 0 without a pre-roll) with length the
  recorded frame span; a take without `--track` places no clip and stays
  exactly as before. The input port is selected explicitly as `--input-port`
  (`-p`/`--port` keep working as aliases); an audio `--track` take accepts it,
  a midi (notes-only) take refuses it.
- Take beds mute their target track's own clips (midi and audio alike) while
  every other track and the click play — the recorded-over content stays out
  of the monitor.
- Run sheet `docs/tests/07-midi.md` (per-epic numbering): the whole flow
  headless with the fake surface — vkey/note take vs the metronome, stop
  (merge), octave-shift while playing, playback, `create audio-track
  --source`, `record --track <audio>` clip placement — recorded PASS on this
  machine on 2026-12-17; a real-PipeWire-output variant (Variant B) is
  documented, deferred on this machine because every real carma stream fails
  at sink creation with `pipewire: Creation failed` (pre-existing: the plain
  `carma record` path fails identically; `pw-cat` plays fine — an
  environment/session quirk to revisit on a desktop audio session).
- Verification: four tickets 00–03 (00 the surface, 01 the note input, 02
  the synth+vkey, 03 the authoring and run sheet); PRs #79–#82 merged, PR
  #83 (ticket 03) reviewed and awaiting merge with tracking issue #78; `cargo
  test` (workspace) green with fmt + clippy clean per ticket.

## 8. Instruments and the plugin host (closed 2026-12-19)

The instrument layer grows from a stub pair to a host seam: the engine stays voice-free and
deterministic, and stateful plugin semantics are settled at the seam. (Closed under the old
single-T2 bookkeeping; the one-T1-per-epic model supersedes it — see `AGENTS.md`.)

- Registry: a document-level `instruments[]` (`{id, format, path}`) with `channel.instrument`
  references on midi tracks; unknown id, unsupported format or missing path fail at plan time.
  `instruments` keys are `staged` for live apply (applied at the next plan or `reload`, like
  `automation`); audio identity is unchanged — referenced instruments render the tone double
  until a voice is served.
- Host process: `carma synth` becomes the plugin host, serving the builtin tone voice and
  loaded CLAP instruments (`clack`) over the midi seam's session mode (notes in ascending
  order, per-window audio returned, one instrument per line). The daemon spawns and keeps the
  host; a dead host keeps today's semantics — midi lines silent, one `error` announce,
  re-attach on the next connection. Fake runs and every existing test keep the in-process
  double.
- Stateful semantics: windows process in ascending order, a loop lap replays its content
  through the instrument again (fixed lap count → deterministic), `send move` restarts the
  pass from the target with fresh instrument state (pure-window lines keep
  jump-without-reset), `pause` freezes host processing, and a midi line rings past its last
  note while the instrument reports its remaining tail. Takes and session `stop` still cut.
- Tone-as-CLAP: the three test CLAP crates merged into one multi-plugin entry (tone, state
  counter, tail echo) with host descriptor selection; CI asserts the host-rendered tone
  byte-matches the in-process double (window and session mode). The natural home for the
  later sampler instrument.
- Run sheet `docs/tests/08-instruments.md`: real-audio, human-in-the-loop (counter loudness
  steps, the tail echo, an external open-source CLAP instrument via `carma instrument add`,
  vkey release feel). The machine's real-sink quirk (epic 7 Variant B: real carma streams
  fail at sink creation with `pipewire: Creation failed`) applies to the external-instrument
  checks; outcomes are recorded in the sheet per its PASS/FAIL/DEFERRED convention.
- Verification: four tickets 00–03 (00 the registry, 01 the host process and session, 02
  stateful semantics and tails, 03 the tone-CLAP equivalence and run sheet); PRs #88–#91
  merged, issues #84/#86/#87 open, #85 closed; `cargo test` (workspace) green with fmt +
  clippy clean per ticket.
- Untouched: midi input (`vkey`, notes-only takes) and their document surface; the second
  in-repo CLAP instrument ships later with the sampler epic.

## 9. Offline render and stems (closed 2026-12-20)

Closed as the first epic of the carma T2 collection (T1 project `render`, PRs #92, #94, #95).

- `carma render`: stand-alone offline render (no daemon, no device, no socket — reads project.json
  directly) writing the mixdown named after the project folder plus one pre-bus stem per track with
  clips into `--output-dir` (default `<project>/render/`), deterministic names, overwrites, no
  timestamps. Bus gain/pan/automation fold only into the mixdown; stems carry track automation only;
  Σ stems ≡ mixdown within `1e-6` absolute while bus processing is linear.
- Engine mix path gained the per-bus submix node: playback, take monitor, live `send autom` and replan
  all route per-track submix → bus apply byte-identically to before (zero audible change).
- `--format wav|ogg|mp3` (default wav, 48 kHz 24-bit) applies to the mixdown and every stem, fixed
  encoder defaults (`vorbis` quality 0.6; LAME 48 kHz stereo CBR 128 kbps joint stereo); ogg pages
  get a fixed stream serial and recomputed checksum so reruns are byte-identical per format.
- Ranges `--from <bar.beat[.subdiv]|frame>`, `--to`, `--bars`, natural content end including
  instrument tails, forever-loop-without-end error hint, empty-range error, clipless explicit range
  renders silence; the metronome click never enters render output; midi renders through the
  instrument seam with registered CLAP instruments loaded; write errors follow the take cleanup
  path. `docs/tests/09-render.md` is the manual render sheet; `cargo test --workspace` green, fmt +
  clippy clean.

## 10. Project history (closed 2026-12-20)

- 00 Archive pre-write project snapshots on save: at 6b56a4c: cargo test (workspace) passed; cargo test -p config passed (unit + 6 history scenarios); cargo test -p cli --test project_surface passed (7 scenarios incl.
- 01 Add history list, restore, undo and redo commands: at b86fdf7: cargo test (workspace), config unit+history, cli history (9 scenarios incl. real fake-capture daemon stop) and clippy -D warnings for config+cli passed; rustfmt --check on touched files passed (workspace fmt has pre-existing audio-io diffs)
- 02 Review the project history epic and add the short run sheet: at 1d7dc5b: full code review of tickets 00-01 found no production defects; added timed-out stop abort regression; cli history 10 passed; workspace cargo test, clippy config+cli -D warnings and rustfmt checks passed; run sheet validated end-to-end with fake capture/daemon

## 11. System audio capture (closed 2026-12-21)

- 00 Surface system monitor ports on the device surface: cargo test --workspace green at cfa7ad3 (63 test suites; rerun after one timing flake in engine count_off_pre_roll_delays_recording_but_click_plays_through, which passed standalone and on full rerun); cargo clippy --workspace --all-targets -D warnings passed; touched files…
- 01 Capture a sink monitor on the take path: at dd61368: cargo test --workspace green (64 suites); cargo clippy --workspace --all-targets -- -D warnings passed; rustfmt --check on touched files passed; touched-path deviation: crates/engine/src/lib.rs record worker ordering for fake monitor capture
- 02 Review the system capture epic, document routing, and add the short run sheet: at 86a4719+a0f807a: fake.rs regression fails pre-fix, passes post-fix; cargo test --workspace green (one known engine timing flake on an early run, green on rerun); clippy audio-io+engine+cli -D warnings passed; rustfmt clean on touched files; whole-epic review done, one…

## 12. Portable device ports and bindings (closed 2026-12-22)

- 00 Publish device keys, monitor links, and the binding catalog CLI: at 1b4e11b: cargo test --workspace green; cargo clippy -p config -p audio-io -p engine -p cli --all-targets -- -D warnings passed; rustfmt --check on all touched files passed
- 01 Route projects through aliased ports resolved from the local catalog: at 0967716: cargo test --workspace green
- 02 Capture a sink monitor through an output alias: at 195242d: cargo test --workspace green; cargo clippy -p engine -p cli -p daemon --all-targets -- -D warnings passed; rustfmt applied to touched files
- 03 Review portable port bindings, document them, and add the run sheet: at 31e1921: review complete, no production defects, stale comments fixed; run sheet fake A1-A3 PASS, real Scarlett B1-B4 DEFERRED (not attached); cargo test --workspace green; clippy audio-io/config/engine/cli -D warnings passed; rustfmt --check touched files passed

## 13. Frontend UX: Song, Bar, Library, Soundbank and Rec (closed 2027-01-02)

- 00 Scaffold the Tauri React frontend shell: at c6ab8b7: Carma mark logo + palette from the SVG; rsvg-convert 512x512 icons/icon.png; pnpm -C frontend run test (6 tests), typecheck and build pass; earlier cargo test/check and tauri:build --debug --no-bundle verified at 2e5dd61
- 01 Agree and build the beat-making shell: at b6b3278: npm --prefix frontend run typecheck/build/test pass (18 tests); cargo test workspace passes; plain Chromium under Vite verified selection, play/mode stop, Chain queue takeover, rejoin, Add beat/pad filters+Create, bass file picker, narrow collapse, no console errors;…
- 02 Agree and build the Design mode panels: at f5ab905: bar/song mode values, song lanes, bar workspace and CSS selectors renamed; frontend typecheck/test/build pass (21 tests); cargo test passed at 80b688b; Chromium verified panels, editing, resize, timeline, narrow alignment and Song mode, no console errors
- 03 Navigate the top-level screens and build Song mode: at 98cd4c8: accepted prototype in frontend/prototypes/screens/; npm --prefix frontend run typecheck, test (27 tests), build pass; cargo test --workspace passes; Chromium 1440x900 verified Bar/Song/Rec switching, Song rows Beat/Pad/Bass, playhead and Play/Stop, no console errors;…
- 04 Build Bar rows, row headers and per-row soundbank selection: at 299aedb: frontend typecheck, build and 23 Vitest tests pass; cargo test workspace passes; Chromium Vite check shows Bar sections, rows, kits, pans and header controls; accepted prototype merged in #110
- 05 Build the Lib screen with tabs, filters and the grid menu: at 8a3f351: frontend test 31 passed, typecheck/build pass, cargo test --workspace passes; Chromium+Vite checked tabs/filter, preview play->stop + toast close, card->Soundbank selection, delete cancel, no console errors; human accepted prototype and implementation appearance; PR…
- 06 Build the Soundbank editor screen with assign flow and plugin slots: at 0c35d0d: frontend typecheck, 36 Vitest tests and build pass; cargo test --workspace passes; Chromium+Vite checked Soundbank assign/unassign, multi-bank, type, key/pad picker, pitch+all notes, plugin/prompt, hidden Bar/Song toggle, no console warnings; human accepted…
- 07 Build the Rec screen with audio toolbar and chop flow: at 701901b: human accepted appearance; frontend typecheck, 39 Vitest tests and build pass; cargo test --workspace passed at ed807e2; Chromium+Vite flow check passed with no console, page or network errors; captures 10-14 in frontend/prototypes/rec/screenshots; PR…
- 08 Spike the sound, soundbank and plugin contract: at e007968: accepted contract in docs/decisions/sound-soundbank-plugin-contract.md; tickets 09-12 refined; git diff --check clean; cargo test --workspace --no-fail-fast ran with all suites passing except pre-existing cli synth_daemon failure (libtest_clap.so not found above…
- 09 Add the audio, sound and soundbank library and CLI: at 052818f: new CLI library scenarios pass (catalog round-trip/validation, media dedup/cleanup, sound notes/cascade, Drum/Pad rules, import refs, playback resolution); updated import/daemon/playback/config tests pass; cargo test --workspace --no-fail-fast: 69 test targets pass,…
- 10 Play Drum and Pad soundbanks through the instrument seam: at 2eae319: cargo test -p engine passes 97/97 including Drum/Pad playback, byte-identity, pitch mapping, pad CLAP load, failures and reload; cargo test --workspace --no-fail-fast passes 69 targets with only pre-existing cli synth_daemon failure (libtest_clap.so not found); cargo…
- 11 Split audio into per-bar takes or files and chop sounds: at 1753875: split_chop CLI 5/5 + config test pass; workspace cargo test all pass except pre-existing synth_daemon libtest_clap.so failure; rustfmt touched files clean; clippy -D warnings blocked by pre-existing config/library/sounds.rs warning, no new warnings
- 12 Store plugin chains and prompt requests for soundbanks and Rec audio: at f4983a9: cargo test --workspace --no-fail-fast exit 0 (73 suites ok, including new cli plugins_prompt 2/2 and synth effect 2/2); rustfmt --check clean on new files; cargo clippy for config/synth/cli shows no warnings in changed code (pre-existing config/library/sounds.rs…
- 13 Review the UX epic and update the roadmap: at 2606b09: removed per-key plugin chains from soundbank schema/CLI/player; both Drum and Pad banks use one bank-wide chain, --key removed, --key input rejected; tests/docs updated; cargo test --workspace --no-fail-fast exit 0; PR #120

