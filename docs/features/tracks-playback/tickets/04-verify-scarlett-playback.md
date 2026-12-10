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
On the real Scarlett Solo, a project with a 44.1 kHz loop plays seamlessly
through the phones output (no seam click at the wrap), the resampled file has
replaced the project-local original once, tracks are audible alongside the
click during a record take, repeated `send play` starts are instant, and the
daemon returns to idle cleanly on stop.

## Scope
- Write the run sheet `docs/tests/verify_playback_scarlett.md` (pattern:
  `docs/tests/verify_daemon_scarlett.md`): device wiring, the 44.1 kHz loop
  fixture and a 48 kHz take recorded with `carma record`, the exact commands
  and expected visible/audible outcome per step.
- Hardware checks: `send play` of the loop project (seam-free wrap audible),
  `ls`/header spot-check that the project-local 44.1 kHz file is now 48 kHz
  and the original is gone, an outside-project source still exists after its
  session, `send record` hears loop + click together, `send stop` returns to
  idle, second `send play` starts without a resample pass.
- Headless prerequisites stay green (`cargo test`) — this ticket adds no
  production code, only the run sheet and the observed results.

## Example
```
# run sheet, shortened
carma send play            -> ok {"lines": 1}; phones output loops seamlessly
head -c 4 media/loop.wav   -> RIFF (48k 24-bit after in-place resample; original 44.1k gone)
carma send record          -> loop + click audible; WAV captures guitar only
carma send stop            -> ok; status reports idle
```

## Out of scope
Anything not observable on this one device setup; tuning the resampler quality
by ear.

## Done when
- Every run-sheet step passes on the real device with the user's confirmation:
  seamless loop wrap, in-place resample verified on disk, outside-project
  source preserved, take mixing audible, instant re-play, clean idle stop.
- Scenario titles:
  - The 44.1 kHz loop wraps with no audible seam over several minutes.
  - `send play` twice: the second start is instant (no rewrite, mtime unchanged).
  - `send record` while the loop plays in a take: loop + click mixed; take WAV is input-only.
