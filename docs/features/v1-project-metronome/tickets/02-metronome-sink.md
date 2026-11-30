---
id: "02"
title: "Sample-accurate metronome rendered through a PipeWire output sink"
kind: AFK
blocked_by: ["00"]
touches: [metronome, audio-io, engine, interfaces]
verify: cli
unsafe_with: ["01"]
---

## Outcome
The metronome crate synthesizes the actual click from `metronome.*`,
`tempo[0]` and `meter[0]`, and `audio-io` gains a real PipeWire output sink. The
engine can render a metronome to a sink (through a fake sink in tests). The
click is never written to a WAV.

## Scope
- `metronome`: render the click as audio — `first_beat.frequency_hz`/`gain` for
  the downbeat, `other_beats.frequency_hz`/`gain` otherwise; beat period =
  `sample_rate × 60 / bpm`; downbeat every `meter[0].numerator` beats; count-off
  pre-roll of `metronome.count_off_bars` bars.
- `audio-io`: a PipeWire output sink that plays an interleaved f32 frame stream
  to a given device; a fake sink for tests that records what it played.
- `engine`: render metronome beats to the sink at sample-accurate positions on
  the `clock`; the click is only ever sent to the sink, never to the recorder.
- Wire the real click through a fake sink in tests and assert the beat samples.

## Example
```text
# pseudocode
met = metronome.new({ enabled:true, first_beat:{880,0.8}, other_beats:{440,0.6},
                      count_off_bars:1 }, tempo=120, meter=4/4, 48000)
render(met, sink, count_off=1)  # 4-bar... no, 1 count-off bar then beats
# beat period 24000 samples; downbeat every 4 beats; click audio in sink stream
# recorder's WAV contains only the captured input, never the click
```

## Out of scope
`carma record` integration and port-by-id resolution (ticket 03); per-beat
terminal output; input pass-through mixing; `carma create`/config surface.

## Done when
- The metronome renders 880 Hz clicks on the downbeat and 440 Hz clicks on
  other beats at 120 bpm (24000-sample period), per `meter[0]`.
- A count-off pre-roll of the configured number of bars is produced before the
  first recorded-beat cycle.
- The fake sink records the rendered beat samples; a recorder running in
  parallel never receives the click.
- Scenarios:
  - Rendering 120 bpm / 4/4 for 2 bars yields a downbeat every 24000 samples
    and a 4-beat cycle; the downbeat sample differs from other-beat samples.
  - `count_off_bars: 1` produces one 4/4 bar of clicks before the metronome
    "starts".
  - A take's WAV header/frames contain no metronome signal (click excluded).

## Requirement confirmation
Confirmed by the user on 2026-11-30 (interview over chat; recorded here for
later sessions):

- **Click waveform**: a 50 ms exponentially-decaying sine at the beat's
  `frequency_hz` × `gain`, starting at phase 0; click length capped at the beat
  period so fast tempos never overlap; the mono click is duplicated to both
  stereo channels.
- **Count-off semantics**: `count_off_bars` full bars of the meter rendered as
  leading beats on the same continuous timeline — downbeats (first_beat tone)
  on bar starts, no gap before the first "real" beat. Whether recording
  auto-starts after count-off is ticket 03's decision, not this ticket's.
- **Engine interface (generalized playback)**: a new `PlaybackSource` trait in
  `interfaces` (`render(&mut self, position: u64, out: &mut [f32])`, fills the
  interleaved stereo window starting at `position` on the timeline); the
  `metronome` crate implements it as a click line; the engine keeps a list of
  playback sources and mixes every registered line into the output sink per
  quantum while capturing input to the recorder on a separate path. Later
  epics implement audio-track playback and MIDI rendering as further
  `PlaybackSource`s; the recorder never receives rendered playback output,
  only the captured input.
- **audio-io**: a real PipeWire output sink implementing `OutputSink`,
  playing an interleaved f32 stream to a given device.
- **Fail fast**: missing/malformed `tempo[0].bpm`, `meter[0].numerator` or
  metronome fields error; an absent `metronome` block or `enabled:false`
  renders no clicks.
- **render_beat**: the skeleton's placeholder pulse is replaced by the real
  click synthesis; `render_beat` renders one beat from the project file.
- **CLI `-d` record path stays click-free** until ticket 03 wires the project
  file.