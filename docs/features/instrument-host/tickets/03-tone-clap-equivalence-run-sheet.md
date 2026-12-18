---
id: "03"
title: "Tone double as a test CLAP plugin and the real-instrument run sheet"
kind: HITL
blocked_by: ["01", "02"]
touches: [synth, tests, docs/tests/08-instruments.md]
verify: cli
unsafe_with: []
---

## Outcome

An in-repo test CLAP plugin (the tone voice compiled as a CLAP instrument) proves the host end-to-end with known audio: CI asserts that host-rendered midi byte-matches the in-process double. A run sheet plays a real open-source CLAP instrument through daemon + host with `vkey` on onboard audio (the Variant B pattern from epic 7) — the human-in-the-loop slice.

## Scope

- In-repo test CLAP plugin: the `ToneInstrument` voice as a small CLAP plugin (per the spike's findings, e.g. built with `clack-plugin`), loadable by the host process, served headless.
- Merge the three test CLAP crates (`test-clap`, `test-clap-counter`, `test-clap-tail`) into ONE crate exposing a multi-plugin entry — the tone, the state counter and the 0.1 s-tail echo as separate descriptors — and give the host descriptor selection: the plugin *inside* a `.clap` file to load is named (registry field or session-wire parameter; the exact selector shape is settled in this ticket's interview), with the first descriptor as the default. The tests then copy one library and select the instrument, and the merged crate is the natural home for a later second in-repo instrument (the sampler, epic 6).
- Equivalence test: render the same midi document twice — in-process double vs the CLAP-hosted tone plugin — and assert the outputs are byte-identical (the host path adds no corruption; window-mode and session-mode both covered).
- Run sheet `docs/tests/08-instruments.md`: real open-source CLAP instrument (e.g. Surge XT or another named in the sheet), daemon + host, notes via `carma vkey`, sound verified on onboard audio; recorded PASS or a documented deferral exactly like Variant B in epic 7 (the machine's real-sink PipeWire quirk), never a silent skip.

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
- Equivalence: host-rendered midi (session and window modes) byte-identical to the in-process double for the same document.
- Run sheet 08 executed and recorded — PASS on this machine, or a documented deferral with the exact blocking environment quirk (Variant B style).
- Scenario titles: the test CLAP loads and renders in CI; session-mode output byte-equals the double; window-mode output byte-equals the double; run sheet PASS recorded, or deferral documented with the blocking cause; one test-clap crate exposes the tone, counter and tail as selectable descriptors and the host loads the named plugin.