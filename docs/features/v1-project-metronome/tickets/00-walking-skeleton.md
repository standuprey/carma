---
id: "00"
title: "Walking skeleton: Config, Metronome and output-sink interfaces wired end-to-end"
kind: HITL
blocked_by: []
touches: [interfaces, config, metronome, audio-io, clock, engine, cli]
verify: cli
unsafe_with: []
---

## Outcome
The new module boundaries exist as real, compiling, wired code: a `Config` trait
with `get`/`set`, a `Metronome` trait, and an output-sink trait — implemented as
fakes and composed in the engine. A trivial path runs through every layer. The
interfaces are reviewed here as code, not on paper.

## Scope
- `interfaces`: declare `Config` (get/set by JSON path over a project document),
  `Metronome` (sample-accurate click scheduling with downbeat/other events), and
  an output sink (accepts an interleaved f32 frame stream for playback). Extend
  the `Device` type and device listing with `direction` and `hardware_channels`.
- `config` crate: a stub/real implementation of `Config` that loads and saves a
  JSON document and resolves dot+index paths.
- `metronome` crate: a `Metronome` implementation that emits beat events from a
  bpm (beat period = `sample_rate × 60 / bpm`) and a meter numerator, marking
  every `numerator`-th beat as the downbeat. (A fake may stand in for the final
  synthesis.)
- `audio-io`: an output-sink trait/interface for PipeWire playback, with a fake
  sink for tests.
- `engine`: compose a fake source + metronome + sink; one trivial path (e.g.
  render one metronome beat through a fake sink) works end-to-end.
- `cli`: expose the skeleton through at least one command path (e.g.
  `carma config get` against a temp project) so the layers are reachable.

## Example
```text
# pseudocode
project = config.load("project.json")          # Config::get by path
beats   = metronome.render(bpm=120, numerator=4, sample_rate=48000)
         # beat 0 -> downbeat, beats 1..3 -> other, period = 24000 samples
sink.play(first_beat_samples)                  # fake sink records what it played
```

## Out of scope
Real PipeWire output sink, port-by-id resolution, `carma create`, `carma devices`
JSON, config command surface details, record rewiring, the full click synthesis
audio path, count-off.

## Done when
- The workspace compiles and `cargo test` passes.
- `Config::get` resolves a dot+index path in a JSON document; `Metronome` yields
  a 24000-sample period at 120 bpm and marks every 4th beat as the downbeat; the
  fake sink receives the rendered beat samples.
- A human reviews the interfaces in this PR: the three new traits are minimal,
  `Device` carries direction and hardware channels, and the CLI/engine reach
  modules only through the declared boundaries.

## Requirement confirmation

Confirmed 2026-11-29 (owner 01a22560-c849-749c-9e91-f18b6295d9a8).

- **JSON representation**: the `config` crate uses `serde_json` and operates on
  generic `serde_json::Value` (no `serde` derive on our types).
- **Metronome output granularity**: the `Metronome` trait emits discrete beat
  events (frame position + `is_downbeat`) from bpm/meter; click audio synthesis
  is out of scope, so a minimal fixed pulse stands in for a click so the fake
  sink can receive rendered beat samples.
- **Config CLI surface**: `carma config get [--config <file>] [<path>]`
  (default `project.json` in cwd) returns the value at the path or the whole
  document when no path; `config set` stays out of the CLI for ticket 00
  (the `Config` trait still declares `set`). Existing `devices`/`record`
  commands stay untouched.