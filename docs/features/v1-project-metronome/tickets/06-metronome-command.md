---
id: "06"
title: "carma metronome: play the click standalone to the routed output port"
kind: AFK
blocked_by: ["05", "03"]
touches: [cli, engine, audio-io, metronome]
verify: cli
unsafe_with: []
---

## Outcome

`carma metronome` is a standalone command that plays the metronome click to the
project's resolved `metronome.output.port` output — no recording — so the click
can be heard and verified independently of a take.

## Example

```text
$ cd ~/projects/metronome_check
$ carma metronome              # play to metronome.output.port at tempo.0.bpm until Ctrl-C
$ carma metronome --bpm 100 --bars 4   # fixed tempo, four bars then exit
```

## Scope

- Add `carma metronome` to the CLI (reusing `-c <project.json>`), playing the
  metronome click to the output port resolved from `metronome.output.port`.
- Optional `--bpm` override and `--bars` (or duration) limit; default runs until
  Ctrl-C.
- Fail fast exactly like `carma record` on a bad project file or an unresolved
  output port.
- Decide with the user whether the live `.`/`|` per-beat indicator prints here.

## Out of scope

- Recording or writing a WAV.
- MIDI, tempo/meter changes over time.

## Done when

- `carma metronome` plays a 120 bpm (or `--bpm`-overridden) click with a
  distinct downbeat, routed to the resolved output port, and Ctrl-C stops it.
- A bad `-c` file or an unresolved `metronome.output.port` fails fast.

## Requirement confirmation

Confirmed 2026-12-03 by the user (all three decisions, "yes to all"):

- **Per-beat indicator:** `carma metronome` prints the live `.`/`|` indicator
  (`|` on the downbeat, `.` on other beats). No count-off backslash: there is
  no recording phase, so every beat is a plain downbeat/other beat.
- **`metronome.enabled:false`:** `carma metronome` always plays (force-enabled).
  It uses the project's tones/tempo/count-off where present, falling back to
  the built-in 880/0.8 downbeat and 440/0.6 other-beat clicks when the disabled
  block omits tones. A silent run would make the independent route check useless.
- **`--bars <n>`:** the limit is whole bars (each `meter[0].numerator` beats);
  `n` must be ≥ 1. No `--duration` alternative. Default (no `--bars`) runs
  until Ctrl-C.