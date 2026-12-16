---
id: "04"
title: Remove take-time automation capture, then verify the feature on the Scarlett
kind: HITL
blocked_by: ["03"]
touches: [daemon, engine, cli, docs/tests]
verify: service
unsafe_with: []
---

## Outcome

Takes never capture automation anymore: `send autom` during a recording take
is refused, a take stops merge nothing (the WAV stays input-only as ever), and
the armed playback pass (`send play --arm-automation`) is the one sanctioned
capture path and the one place performed moves become audible. `docs/tests/06`
is reworked to document that behaviour and then run on the Scarlett Solo,
closing the loop the fake-device and offline-render tests only exercise
headlessly.

## Scope

- **Production (this ticket, expanding the original docs-only scope; the user
  overruled splitting the removal into its own ticket):**
  - `daemon` `send autom` refuses while a recording take runs, with `take-time
    automation capture is not supported; use send play --arm-automation`
    (throughout the take, count-off and recording alike); the take-stop no
    longer merges any episode.
  - `engine`: a take plan wires no live capture session (no episode, no live
    grid, no per-clip live mixes) — clips mix statically via `build_lines`,
    like offline render; `apply_tempo_meter` keeps only the click rebase; the
    `CarmaEngine::live` take session and `push_automation` are removed.
  - `cli`: `send autom` help/usage text says playback session, refused during
    a take.
  - Tests reworked to match: the take-acceptance scenario becomes a refusal
    scenario (engine + daemon + a new CLI test); `cargo test`, fmt and clippy
    stay clean.
- **Documentation:** `docs/tests/06-automation-capture.md` reworked — Check A
  becomes take refusals + input-only WAV + no stop merge, Check E becomes a
  mid-take tempo click re-grid with the take still refusing `send autom`, and
  the acceptance summary / notes follow. The playback-side checks it already
  covered (B audition/discard, C armed-capture merge, D pause/resume) keep
  working unchanged and carry the audibility of the feature, now that the take
  itself holds no automation.
- **Execute it once on hardware and record the result** (or explicitly mark it
  pending with the reason), leaving at most one open item: any hardware bug
  found becomes a follow-up ticket, never a silent fix inside this one.

## Requirement confirmation

Confirmed in this run's review conversation (2026-12-15, with the user):

- **Remove take-time capture:** `send autom` during a take is refused outright
  with `take-time automation capture is not supported; use send play
  --arm-automation`; the take keeps recording and stops cleanly with no merge.
  (Deferred wholesale to MIDI input later: the shared episode/grid/merge
  machinery survives through the armed-playback path for a future MIDI take
  capture to reuse.)
- **Takes keep applying document curves to their monitor bed:** recorded bed
  clips still render through their track/bus `automation` curves (ticket 00's
  take-side application) — only *capture* is removed.
- **Sheet Check A = no moves at all** (take + refusals + input-only WAV + no
  merge); **Check E = a mid-take `tempo[0].bpm` 120 → 90 click re-grid where
  the take still refuses a move** — the old capture-grid-split math is dropped
  (run sheet 04 already owns the click re-grid).
- **Self-contained in ticket 04:** the user overruled the separate-ticket
  recommendation; the removal lands here, not as ticket 05, and this ticket's
  gate and scope are updated to carry the production change.
- **Current-behavior coverage otherwise unchanged:** unarmed playback audition
  (moves discarded at stop) and armed capture (`--arm-automation` merges at
  stop) are the live paths, `config set` on automation keys answers `staged`
  (authoring, never live), and `--automation-only` stays retired.

## Example

```text
$ carma send record -p <inst-id>
$ carma send autom tracks.trk-1.gain 0.7
err: take-time automation capture is not supported; use send play --arm-automation
$ carma send stop                        # WAV finalizes; nothing merges

$ carma send play --arm-automation       # the one capture path
$ carma send autom tracks.trk-1.gain 0.7 # heard now, gathered into the episode
$ carma send stop                        # merges into project.json
```

## Out of scope
Fixing hardware issues found (they become their own tickets), MIDI capture,
curve editing UI, re-introducing a take-time capture path, any engine or
protocol change beyond what this removal requires.

## Done when
- `send autom` while a take records answers the sync `err` for count-off,
  recording and unknown targets; the take keeps running; `send autom` while
  idle still answers `no recording take`.
- A take stop writes the WAV and *no* `automation` member; the armed playback
  stop still merges its episode and stages one `config` event per changed
  curve.
- A take plan holds no live capture session; its automated bed clips still
  play through document curves; mid-take `apply_tempo_meter` still re-grids
  the click and no longer touches a take grid.
- `docs/tests/06-automation-capture.md` is rewritten for the removed path and
  reads as the standard numbered run sheet with Check A and Check E reflecting
  the refusal behaviour; a human ran it (or explicitly deferred it with a
  stored reason) and the result is recorded next to the sheet with any
  anomalies noted.
- `cargo test`, `cargo fmt --check` and `cargo clippy` are clean.
