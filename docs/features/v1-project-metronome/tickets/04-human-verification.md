---
id: "04"
title: "Real Scarlett + headphones: metronome, port routing, media output"
kind: HITL
blocked_by: ["03", "05"]
touches: [engine, cli, audio-io, metronome]
verify: cli
unsafe_with: []
---

## Outcome
A human verifies the whole epic on real hardware: record inside a project with
the metronome audible through the chosen output port, routed to the Scarlett and
headphones, writing a clean take to `media/`.

## Scope
- Document the manual procedure (like `docs/test_recording.md` for v0) covering
  the Scarlett Solo instrument input, headphones as the output, and a real
  metronome take.
- Run the take and record observed results as acceptance evidence.

## Example
```text
$ carma create ~/projects "Metronome Check"     # Scarlett input + headphone output ports
$ cd ~/projects/metronome_check
$ carma config set metronome.enabled true
$ carma config set tempo.0.bpm 120.0
$ carma record -p <scarlett_input_port_id>
# hear 120 bpm clicks on the headphones; downbeat distinct; . . . | pattern;
# Ctrl-C -> good_carma.../metronome_check/media/<take>.wav
```

## Out of scope
Any new feature code; this ticket is verification only.

## Done when
- The click is audible and synced to 120 bpm on the headphones, with a distinct
  downbeat, routed to the output port resolved from `metronome.output.port`.
- The recorded `media/<take>.wav` is the instrument only (no click), valid
  WAV, length sample-accurate against a timer, no dropouts/underruns.
- A take with `metronome.enabled: false` records normally via the project input
  port; `-d` is confirmed removed.
- Scenarios:
  - 5 timed seconds at 120 bpm yields a WAV ≈ 5 s and ≈ 240000 frames.
  - The downbeat is audibly distinct from other beats throughout a ~30 s take.

## Requirement confirmation

Confirmed: replace the v0 manual procedure in-place with the v1 project-based
flow (no new doc file); the human runs every step manually from the written
instructions (no CLI driving by the assistant). Hardware confirmed present:
Scarlett input `Scarlett Solo (3rd Gen.) Input 2 Inst/Line`, output
`Scarlett Solo (3rd Gen.) Headphones / Line 1-2`; `metronome.output.port` must
be re-routed to the headphone output (the create-time default points at the
first output). String `config set` values must be JSON-quoted.