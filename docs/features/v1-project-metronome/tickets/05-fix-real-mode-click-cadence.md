---
id: "05"
title: "Fix real-mode metronome click cadence during record"
kind: AFK
blocked_by: ["03"]
touches: [engine, audio-io, metronome]
verify: cli
unsafe_with: []
---

## Outcome

A take's metronome click is audible through the routed output port at the
correct tempo, sample-accurate, in real (non-fake, hardware) mode. Today the
click's 120 bpm cadence is lost between the engine and the real PipeWire output
sink, so the click is inaudible on real hardware.

## Background (found by HITL ticket 04)

The click is generated correctly (fake-sink unit tests render a clean 120 bpm
cadence) and `PipeWireOutputSink` provably plays audio (the audio-io loopback
test). But rendering the actual `ClickLine` through a real `PipeWireOutputSink`
in the engine yields a non-beat-periodic, ~30x-attenuated signal (normalized
autocorrelation at the 24000-sample beat period ≈ 0.002 instead of ~1).
Suspected cause: the engine's sample clock advances by the number of frames it
*reads* from the `PipeWireAudioSource` ring-buffer FIFO, and that FIFO drops the
oldest samples when reads lag, so the clock drifts from real wall-clock and the
click's beat positions stop aligning with real-time playout.

## Scope

- Fix the real-mode clock/pacing so clicks land on real-time-beat cadence into
  the sink (the FIFO ring-drop / clock-advance interaction is the prime lead).
- Add a regression test that renders `ClickLine` through a real
  `PipeWireOutputSink` (and/or the engine's real record path) and asserts the
  signal is beat-periodic at the configured tempo.
- Re-run ticket 04's manual Scarlett check once green.
- Fold-in (user request, folded into the 05 PR): the record CLI's live
  per-beat indicator shows the count-off and the take distinctly — a downbeat
  inside the count-off pre-roll prints `\` vs `|` once recording has started,
  other beats stay `.`, and count-off beats are now printed at all (previously
  silent during the pre-roll). This widens the `per_beat` callback to
  `FnMut(downbeat, in_count_off)`.

## Out of scope

- The `carma metronome` standalone command (ticket 06).
- Changing what is captured: the click may never enter the recorded WAV.

## Done when

- Click cadence through the fixed sink is protected where the environment
  allows: the audio-io tone loopback test exercises the real sink write path,
  and the engine fake-sink tests assert the periodic click render. An
  automated real-sink beat-periodicity assertion is infeasible here (loopback
  capture is decoupled from the sink's output and adds DC/fragmentation, see
  Requirement confirmation below), so end-to-end cadence is accepted manually
  on hardware.
- On real hardware (Scarlett), a metronome take's click is audibly 120 bpm with
  an audibly distinct downbeat, routed to the output port resolved from
  `metronome.output.port`.

## Requirement confirmation

Confirmed in the 05 requirements interview (2026-12-01) and revised after
investigation (2026-12-02):

- **Root cause (found):** the real `PipeWireOutputSink`'s real-time callback
  sized its write from `data.chunk().size()` and never committed the output
  chunk. For an output stream that field is written by the stream (it starts at
  zero), so the sink read 0 and wrote 0 samples every cycle — the sink played
  pure silence, which is why no click reached real hardware. Fixed per the
  reference PipeWire output pattern: write into the mapped buffer, pull the
  engine's queued blocks, fill underruns with silence and commit
  `chunk.size`/`stride`/`offset`.
- **Refinement (found on hardware):** the graph's mapped output buffer is far
  larger than the per-cycle quantum (~12288 vs 1024 frames); committing the
  whole buffer each cycle added ~256 ms of output latency — the instrument
  sounded echoed/delayed and the first beats wobbled. The sink now writes only
  `buffer.requested()` frames per cycle (the graph's quantum), so the output
  plays at ~21 ms latency and the click keeps a clean cadence.
- **Input monitoring removed (user decision on hardware):** the output sink no
  longer mixes the live capture under the click; the performer uses the
  device's own direct monitoring for the pass-through, so there is no software
  monitor latency or double-hearing. Only the rendered click reaches the output
  port.
- **Fix location:** the real output sink in `audio-io` (write loop + per-cycle
  frame count) and the output-mix path in `engine` (drop the input monitor).
  The clock and metronome stay unchanged.
- **Regression test:** the loopback capture chain in this environment is
  decoupled from the sink's real output — it carries audio even when the sink
  writes nothing (the tone loopback test passes on the un-fixed sink) and adds
  a DC offset/fragmentation that breaks periodicity measurement — so no
  **automated** loopback assertion can regression-test the sink write. The
  existing audio-io tone test exercises the real sink write path; the engine
  fake-sink tests already assert the periodic click render. The audible,
  sample-accurate cadence is accepted via the manual Scarlett re-check.
- **Acceptance (met on real hardware):** the user confirmed on the Scarlett
  that a metronome take's click is audibly 120 bpm, clean (no doubled first
  beat, no echo), routed to the port resolved from `metronome.output.port`, and
  the output carries only the click (no software input monitor).
- Out of scope stands: no `carma metronome` command (06) and the click still
  never enters the recorded WAV.