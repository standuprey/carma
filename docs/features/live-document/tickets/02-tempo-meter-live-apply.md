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

## Requirement confirmation

Settled with the user before implementation:
1. Rebase anchor (nearest current beat): preserve the played grid exactly up to the
   currently-sounding beat `k` (beats before `k` keep byte-identical frame positions), then
   continue from `k` at the bpm/numerator the new document says is in effect at `k`. When a
   faster new tempo would place the next beat at or before the swap window (whose click would
   silently be lost), slide the anchor forward to the first beat whose new-grid positions are
   all in the future, delaying the audible change by that beat so no beat is ever skipped.
2. Rebase scope: applies to the active session's click line wherever one exists - a recording
   take with the metronome enabled, count-off pre-roll included. `send play` sessions carry no
   click line today and stay untouched; adding one is a later extension.
3. Failed apply: a `config` notify that cannot be marshalled (e.g. a non-numeric bpm) answers
   a sync `err` on that request; `reload` keeps its `ok` (it only promises document validity)
   and, if a live session's rebase fails, broadcasts an `error` event. The previously playing
   grid keeps running either way.
4. `reload` applies the same tempo/meter rebase as a live notify (this ticket's keys only);
   `tracks`/`playback`/`buses`/`metronome` notifies stay acked `eligible` and are not mutated
   (tickets 03-04, or never for `metronome.*`).

## Done when
- Change bpm mid-take (headless `CARMA_CAPTURE=fake`): subsequent clicks land at the new tempo
  on the current beat with no doubled or skipped beat at the change frame.
- Change meter mid-playback: the grid downbeat re-derives at the boundary from the new
  numerator/denominator.
- The take WAV's captured audio is unchanged by a live tempo change.
- After the change, `carma status` position continues with no jump or restart.