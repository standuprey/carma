---
id: "03"
title: "Tone double as a test CLAP plugin and the real-instrument run sheet"
kind: HITL
blocked_by: ["01", "02"]
touches: [synth, config, cli, tests, docs/tests/08-instruments.md]
verify: cli
unsafe_with: []
---

## Outcome

An in-repo test CLAP plugin (the tone voice compiled as a CLAP instrument) proves the host end-to-end with known audio: CI asserts that host-rendered midi byte-matches the in-process double. A run sheet plays a real open-source CLAP instrument through daemon + host with `vkey` on onboard audio (the Variant B pattern from epic 7) — the human-in-the-loop slice.

## Scope

- In-repo test CLAP plugin: the `ToneInstrument` voice as a small CLAP plugin (per the spike's findings, e.g. built with `clack-plugin`), loadable by the host process, served headless.
- Merge the three test CLAP crates (`test-clap`, `test-clap-counter`, `test-clap-tail`) into ONE crate exposing a multi-plugin entry — the tone, the state counter and the 0.1 s-tail echo as separate descriptors — and give the host descriptor selection: the plugin *inside* a `.clap` file to load is named (registry field or session-wire parameter; the exact selector shape is settled in this ticket's interview), with the first descriptor as the default. The tests then copy one library and select the instrument, and the merged crate is the natural home for a later second in-repo instrument (the sampler, epic 6).
- Register external CLAP instruments:
  `carma instrument add <library.clap> [--id <id>] [--plugin <id>] [-c <project.json>]`
  validates the project, copies the library into `<project>/plugins/`, enumerates the
  library's plugin descriptors (printed for the human to pick), and appends an
  `instruments[]` entry `{id, format: "clap", path, plugin?}` — the id defaults
  from the file stem, an existing id is refused, a `--plugin` id the library does
  not expose is refused. `carma instrument list` prints the registered entries.
- vkey release refinement (directions §9 misc backlog): at start, best-effort
  `PushKeyboardEnhancementFlags(REPORT_EVENT_TYPES)`, popped on exit. When the
  terminal reports event types, Press opens a note, Repeat is ignored, Release
  closes it and a Press of an already-held key is ignored (no auto-repeat
  toggling); on a dumb terminal (no event types) the re-press-to-close fallback
  stays. The press-on/press-off feel is a run-sheet HITL check.
- Equivalence test: render the same midi document twice — in-process double vs the CLAP-hosted tone plugin — and assert the outputs are byte-identical (the host path adds no corruption; window-mode and session-mode both covered).
- Run sheet `docs/tests/08-instruments.md`: real open-source CLAP instrument (e.g. Surge XT or another named in the sheet), daemon + host, notes via `carma vkey`, sound verified on onboard audio; recorded PASS or a documented deferral exactly like Variant B in epic 7 (the machine's real-sink PipeWire quirk), never a silent skip. The sheet runs all three voices 100% HITL — the merged crate's counter and tail descriptors plus the external instrument — and includes the vkey press-on/press-off feel check.

## Example

```text
# equivalence
render(document, midi clip, in-process double) -> a.wav
render(document, midi clip, CLAP-hosted tone)  -> b.wav
a.wav == b.wav   # byte-identical

# run sheet (HITL)
daemon up + host up + real .clap instrument loaded
vkey plays notes -> audible instrument voice on onboard audio
```

## Out of scope

A real instrument in CI; VST3/AU; plugin UI; automated audio asserts on the real instrument (human ear + run sheet only).

## Done when

- The test CLAP plugin loads in the host and renders midi headless in the workspace test suite.
- Register: `carma instrument add` copies a library into `plugins/` and appends a
  registry entry (enumerated descriptors, refused dupes/wrong ids), `carma
  instrument list` prints them; the tone-equivalence document renders through
  the register-added `.clap` path like any user instrument.
- vkey: with keyboard event types enabled a held key opens once and closes on
  release (auto-repeat never toggles); dumb-terminal re-press-to-close still
  works.
- Equivalence: host-rendered midi (session and window modes) byte-identical to the in-process double for the same document.
- Run sheet 08 executed and recorded — PASS on this machine, or a documented deferral with the exact blocking environment quirk (Variant B style).
- Scenario titles: the test CLAP loads and renders in CI; session-mode output byte-equals the double; window-mode output byte-equals the double; run sheet PASS recorded, or deferral documented with the blocking cause; one test-clap crate exposes the tone, counter and tail as selectable descriptors and the host loads the named plugin; `carma instrument add`/`list` register a copied library and the vkey event-type modes hold/release correctly.

## Requirement confirmation (2026-12-18)

Interview-settled decisions, confirmed by the user:

- Selector shape: a `plugin` field on `instruments[]` registry entries names the
  CLAP descriptor inside the `.clap` file; absent means the first descriptor and
  the session wire (`SessionCommand::Start`) and transport twin stay unchanged.
  A `plugin` id the library does not expose refuses the session start with an
  error naming it — never a silent fallback to the first descriptor.
- One merged `test-clap` crate (name kept, `test-clap-counter`/`test-clap-tail`
  deleted) with descriptors in order tone → counter → tail, today's ids; tests
  copy one library and select the descriptor through the registry.
- The tone descriptor is an exact port of `ToneInstrument`'s DSP and the
  equivalence asserts byte-identical output in session and window modes.
- Run sheet 08 is 100% HITL and covers the counter, the tail and an external
  CLAP instrument (Surge XT or another documented; system install is a human
  prerequisite), plus the vkey press-on/press-off feel; recorded PASS or a
  documented deferral with the exact blocking cause.
- `carma instrument add`/`carma instrument list` register external libraries by
  copying into `<project>/plugins/` and appending `instruments[]` entries
  (refuse existing ids and unknown `--plugin` ids); the equivalence document
  renders through the register-added path.
- vkey: best-effort `REPORT_EVENT_TYPES` keyboard enhancement; event-type
  terminals use Press/Repeat/Release semantics, dumb terminals keep
  re-press-to-close; unit tests pin both modes.
- Touched modules extend to `cli` (register commands, vkey) and `config`
  (`InstrumentConfig.plugin`).