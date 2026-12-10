---
id: "01"
title: Play clips via send play, mixed into record takes
kind: AFK
blocked_by: ["00"]
touches: [playback, engine, daemon, cli]
verify: cli
unsafe_with: []
---

## Outcome
`carma send play` runs a wall-clock-paced playback session that mixes every
configured clip into the resolved output port; `send stop` ends it; status
reports `"playing"` with a growing position; `send record` plays the same
clips alongside the metronome click. 48k sources only in this ticket — any
other rate fails fast with a clear "resample required" error (ticket 02 lands
the real behavior).

## Scope
- New workspace crate `crates/playback`: a streaming PCM WAV reader (16-bit,
  24-bit, 32-bit float; 48 kHz; mono duplicated to both channels; file stays
  disk-backed — each render window seeks and reads only its span) and a `Clip`
  `PlaybackSource` rendering source content at clip position..position+length
  on the session timeline, scaled by the track's `channel.gain.value`.
- A document→lines builder: walk `tracks[].clips[]`, resolve `content.source`
  against `sources[]`, resolve the output route from `track.channel.output.bus`
  → `buses[].channel.output.port`; all lines must resolve to the same port
  (one sink per project), any miss fails before anything starts.
- `CarmaEngine::run_playback(lines)` — paced by wall clock like
  `run_metronome`, rendering the lines into the engine's sink in quantum
  windows, stoppable without a signal. Zero lines is a legal (silent) session.
- Daemon: `play` request plans the lines, resolves the output device (fake
  surface under `CARMA_CAPTURE=fake`), starts the session as the single
  active slot — `record` while playing and `play` while recording are refused
  (`"already playing"` / `"already recording"`). `stop` ends whichever is
  active. Status snapshot gains `state: "playing"` with the same growing
  `position`; subscribers get the `state` transition and ~20 Hz `position`
  events during playback, mirroring the take path. Protocol crate unchanged
  (`cmd`/`state` are strings).
- Takes: `plan_record` loads the same clip lines into the engine's playback
  list so a take mixes click + clips; clips start at their document position
  from session frame 0 (the count-off pre-roll does not delay them).
- CLI: `carma send play`, usage text.

## Example
```
carma send play          -> ok {"lines": 1}
carma status             -> {"state":"playing","position":2048,"take":null}
carma send record        -> err "already playing"
carma send stop          -> ok {"position": 24000}; status -> idle
carma send play          -> err "no playback device for output port …" (unresolved route)
carma send play          -> err "sample rate 44100 requires the built-in resampler (ticket 02)" (non-48k source)
```

## Out of scope
Resampling (ticket 02), loop-region wrapping (ticket 03), pause, moving the
start position, per-line output routes.

## Done when
- Fake-sink integration (`CARMA_CAPTURE=fake`): a fixture 48k 24-bit stereo
  clip recorded via `WavRecorder` reaches the sink at the clip gain; a clip at
  position 1 s keeps the first 48000 sink frames silent.
- A take with metronome + clip mixes both into the sink; the take's WAV
  contains only the captured input.
- Status/`state`/`position` events flow during playback and return to idle on
  stop; the exclusivity errors above are exact.
- Scenario titles:
  - Playing a missing source file errors before the session starts.
  - A non-48k source fails with "resample required"; nothing starts.
  - Zero-line project plays silently, reports `{"lines": 0}`, stops cleanly.
  - Stop while idle still errors `not recording or playing`.
