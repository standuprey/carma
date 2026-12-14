---
id: "04"
title: Verify automation capture on the Scarlett
kind: HITL
blocked_by: ["02"]
touches: [docs/tests]
verify: service
unsafe_with: []
---

## Outcome
`docs/tests/06-automation-capture.md` documents the hardware run of the automation feature on
the Scarlett Solo, closing the loop that the fake-device and offline-render tests only exercise
headlessly: live monitoring of moves during a real take, the stop-time merge, and replaying the
merged curve on hardware.

## Scope
- Write the numbered run sheet under `docs/tests/` following the existing 01–05 format.
- Execute it once on hardware and record the result (or explicitly mark it pending with the
  reason), leaving at most one open item: any hardware bug found becomes a follow-up ticket,
  never a silent fix inside this one.

## Example
```text
# run sheet outline
1. record a take on the Scarlett while a script issues send autom gain/pan moves
2. hear the moves in the monitor mix immediately; WAV stays input-only
3. stop; project.json gained automation points at the performed beats
4. play; the merged curve sounds (gain/pan follow the previously performed moves), zipper-free
5. mid-take tempo change via config set: previously performed points stay on the old grid,
   new moves on the new one
6. pause/resume during the pass: capture keeps its clock alignment
```

## Out of scope
Fixing hardware issues found (they become their own tickets), MIDI capture, curve editing UI,
any engine or protocol change not required to produce this sheet.

## Done when
- The run sheet exists in the standard numbered format and every step names its expected
  observable result.
- A human ran the take (or explicitly deferred it with a stored reason), and the result is
  recorded next to the sheet with any anomalies noted.
- `cargo test` stays green (no production code changes expected in this ticket).
