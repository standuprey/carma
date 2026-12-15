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

## Requirement confirmation

Confirmed in the start interview (2026-12-15, user answered yes to all three and approved the
04/05 project setup pattern):

- **Current-behavior coverage:** the sheet documents the feature as of the merged ticket 03 — a
  recording take's `send autom` moves (monitor + input-only WAV + stop merge), unarmed playback
  audition (moves discarded at stop), the armed pass (`send play --arm-automation` merge), and
  `config set` on automation keys answering `staged` (authoring, never live). `--automation-only`
  is retired and appears nowhere in the sheet.
- **Check E tempo values:** mid-take `config set 'tempo[0].bpm'` 120 → 90 bpm, mirroring run
  sheet 04's click-rebase test; the sheet adds the automation angle (pre-change points keep
  old-grid beats, post-change points convert on the 90 bpm grid, episode stays ascending).
- **Setup pattern:** reuse run sheets 04/05 — `carma create`, Master bus and metronome routed to
  the Scarlett headphones, one `trk-1` track (empty clips for the take checks, then wired to the
  recorded take WAV as `tracks[0].clips[0]` for the playback checks).
- **Execution:** deferred — the human performer is not at the machine during this ticket; the
  sheet's Result block is marked PENDING with the stored reason, the hardware run is the one open
  item, and any hardware bug found during the run becomes its own ticket.

## Out of scope
Fixing hardware issues found (they become their own tickets), MIDI capture, curve editing UI,
any engine or protocol change not required to produce this sheet.

## Done when
- The run sheet exists in the standard numbered format and every step names its expected
  observable result.
- A human ran the take (or explicitly deferred it with a stored reason), and the result is
  recorded next to the sheet with any anomalies noted.
- `cargo test` stays green (no production code changes expected in this ticket).
