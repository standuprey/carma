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

## Out of scope

- The `carma metronome` standalone command (ticket 06).
- Changing what is captured: the click may never enter the recorded WAV.

## Done when

- A real-sink regression test asserts the click reaches the sink
  beat-periodically at the configured tempo.
- On real hardware (Scarlett), a metronome take's click is audibly 120 bpm with
  an audibly distinct downbeat, routed to the output port resolved from
  `metronome.output.port`.