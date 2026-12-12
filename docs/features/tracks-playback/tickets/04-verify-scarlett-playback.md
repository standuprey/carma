---
id: "04"
title: Verify loops and track playback on the Scarlett
kind: HITL
blocked_by: ["02", "03"]
touches: [playback, daemon, cli]
verify: device
unsafe_with: []
---

## Outcome
On the real Scarlett Solo, a project whose loop was imported with `carma
import` (so the media file is 48 kHz) plays seamlessly through the phones
output (no seam click at the wrap); the 44.1 kHz original survives as the
import input and the media copy is 48 kHz, tracks are audible alongside the
click during a record take, repeated `send play` starts are instant, and the
daemon returns to idle cleanly on stop.

## Scope
- Write the run sheet `docs/tests/verify_playback_scarlett.md` (pattern:
  `docs/tests/verify_daemon_scarlett.md`): device wiring, a 44.1 kHz loop
  fixture imported with `carma import` and a 48 kHz take recorded with
  `carma record`, the exact commands and expected visible/audible outcome per
  step.
- Hardware checks: `carma import media44/loop.wav` then `send play` of the
  loop project (seam-free wrap audible), `ls`/header spot-check that the
  media copy is 48 kHz and the 44.1 kHz original still exists, `send record`
  hears loop + click together, `send stop` returns to idle, second `send
  play` starts instantly (no conversion pass).
- Headless prerequisites stay green (`cargo test`) — this ticket adds no
  production code, only the run sheet and the observed results.

## Example
```
# run sheet, shortened
carma import ../fixtures/drums44.wav -> imported media/drums44.wav (converted: 44100 Hz -> 48000 Hz, 24-bit)
carma send play            -> ok {"lines": 1}; phones output loops seamlessly
head -c 4 media/drums44.wav   -> RIFF (48k 24-bit media copy; 44.1k original untouched)
carma send record          -> loop + click audible; WAV captures guitar only
carma send stop            -> ok; status reports idle
```

## Out of scope
Anything not observable on this one device setup; tuning the resampler quality
by ear.

## Requirement confirmation
Confirmed in the ticket-start interview (2026-12-12):
- The 44.1 kHz loop fixture is generated deterministically (kick–snare–hat,
  a distinct hit near the loop end) and committed at
  `docs/tests/fixtures/drums44.wav`; the run sheet imports it with
  `carma import` so the media copy is 48 kHz and the 44.1 kHz original
  survives at its own path.
- Seam acceptance is by ear on the Scarlett headphones, listening ≈ 3 minutes
  (a few-second loop wraps many times); no output-capture analysis — the
  daemon only records input.
- Scratch project lives at `~/carma-playback-verify` (mirrors the daemon run
  sheet's `~/carma-verify`).
- Run sheet at `docs/tests/verify_playback_scarlett.md` follows the daemon
  run sheet's structure: wiring, exact commands and expected output per step,
  acceptance checklist. No production code; `cargo test` stays green.
- Behavior fixes folded into this ticket (staging review):
  - Clips in a take no longer sound under the count-off clicks: during a
    take the click line plays its count-off beats from session frame 0
    while capture waits, and clips are delayed by the count-off offset so
    the loop's first frame lands on the take's first recorded beat
    (`playback::TakeClipLine`).
  - The bed loops through the whole take (previously deferred as
    "looped-take transport"): clips fold against the enabled
    `playback.loops` regions exactly like a `send play` session, and the
    click rides the same folded grid so it stays time-tight with the
    loop's first beat (`playback::FoldedLine`). The take plan now resolves
    and validates `playback.loops` fail-fast like the play path. The
    session position is untouched: capture (and `written_frames`) stay
    linear while the audible bed loops.
  - `send play` is unaffected (no count-off). The shared window-folding
    helper moved into `playback::fold_window` (used by both `run_playback`
    and the take wrappers). Regression tests: take-clip delay
    silence/straight-through/straddle-window, folded-line seam folding, and
    an engine take-mix test asserting the bed wraps across lap boundaries.

## Done when
- Every run-sheet step passes on the real device with the user's confirmation:
  seamless loop wrap, 48 kHz media copy verified on disk, 44.1 kHz import
  original preserved, take mixing audible, instant re-play, clean idle stop.
- Scenario titles:
  - The imported loop wraps with no audible seam over several minutes.
  - `send play` twice: the second start is instant (no conversion pass).
  - `send record` while the loop plays in a take: loop + click mixed; take WAV is input-only.
