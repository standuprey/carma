---
id: "00"
title: Close the tracks-playback epic and renumber the roadmap
kind: AFK
blocked_by: []
touches: [docs]
verify: cli
unsafe_with: []
---

## Outcome
The "Tracks and loops playback from project.json" epic moves from `docs/directions.md` to
`docs/history.md` as a dated entry mirroring prior closed epics, and the remaining roadmap
sections renumber so the build order has no gap. `docs/features/tracks-playback/` stays intact
as the accepted decision trace.

## Scope
- Add a `history.md` section with a dated heading, the bullet trace (playback spine, media
  import, loop-region wrap, Scarlett verification), and a pointer to `docs/features/tracks-playback/`.
- Remove the section from `docs/directions.md` and renumber the remaining epics `2`→`1` … `6`→`5`.
- Leave `docs/features/tracks-playback/feature.json`, `progress.json`, and `tickets/` untouched.

## Example
```text
# directions.md before
## 1. Tracks and loops playback from project.json
## 2. Live document application (the backlog epic lands)

# directions.md after
## 1. Live document application (the backlog epic lands)

# history.md after
## Tracks and loops playback (closed 2026-12-12)
...
Details: `docs/features/tracks-playback/`.
```

## Out of scope
- Deleting or migrating the older closed-epic folders that are already removed in the working tree.
- Any behavior change to the engine, daemon, or CLI.

## Done when
- `history.md` has a dated tracks-playback entry that links to `docs/features/tracks-playback/`.
- `directions.md` no longer lists tracks-playback, and the remaining sections are renumbered
  1..5 with no gap.
- `git status` after the change shows only `docs/directions.md` and `docs/history.md` modified;
  `docs/features/tracks-playback/` content is unchanged.