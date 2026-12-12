---
id: "02"
title: Live-apply tempo and meter with a mid-take click-line rebase
kind: AFK
blocked_by: ["01"]
touches: [engine, metronome, config]
verify: cli
unsafe_with: []
---

## Outcome
A whitelisted `tempo`/`meter` change (via `config set` or `reload`) re-grids the live click
line from the change frame at the next quantum boundary: subsequent beats land on the current
beat at the new tempo/meter, with no audibly doubled or skipped beat. This applies during a
playback/metronome session and mid-take; recorded take audio is untouched.

## Scope
- Marshal the `tempo[]`/`meter[]` slice into engine shared state at the quantum boundary.
- Rebase the `ClickLine`: from the change frame, beats re-input at the new tempo/meter, nearest
  current beat; no beat is played twice or skipped at the change.
- Works live during a take and within `run_metronome`/playback sessions.
- The take WAV's already-captured audio is not altered by the change.

## Example
```text
# bpm changes 120 -> 100 in the middle of a take
config set tempo[0].bpm 100   # change frame F
engine: at the next boundary >= F, rebuild click grid from F at 100 bpm
        -> the beat currently sounding plays once at the old value, then the new grid
```

## Out of scope
- Applying the other whitelist keys (output route, tracks/clips/gains) — tickets 03-04.
- Tempo changes affecting already-captured recorded audio.

## Done when
- Change bpm mid-take (headless `CARMA_DEVICES=fake`): subsequent clicks land at the new tempo
  on the current beat with no doubled or skipped beat at the change frame.
- Change meter mid-playback: the grid downbeat re-derives at the boundary from the new
  numerator/denominator.
- The take WAV's captured audio is unchanged by a live tempo change.
- After the change, `carma status` position continues with no jump or restart.