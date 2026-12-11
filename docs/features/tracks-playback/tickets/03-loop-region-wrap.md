---
id: "03"
title: Wrap the timeline at playback.loops regions
kind: AFK
blocked_by: ["01"]
touches: [playback, engine, daemon]
verify: cli
unsafe_with: ["02"]
---

## Outcome
In playback sessions, enabled `playback.loops` regions are looping sections on
the session timeline: the session walks the timeline linearly and, when it
reaches an enabled region, cycles inside `region.start..=` `region.end` for
the region's repeat count before continuing. A render window that crosses a
section's end frames the tail followed immediately by the region's head as one
contiguous sink block — no gap, no extra silence, no sample drift — and the
wrap renders identically on every lap, independent of where the session
position is. Record takes stay linear: loop regions never wrap a take.

## Scope
- Playback sessions walk the document timeline linearly; enabled
  `playback.loops` regions are sections in document order.
- While a section is active the position cycles inside `start..=end`:
  `repeat_count: "forever"` never leaves the section; an integer count `N`
  plays exactly `N` total passes, then the walk continues linearly past the
  section's end.
- A window straddling a section's end renders `[pos, end)` then
  `[start, start + remaining)` into the same sink block; clips whose content
  crosses the end stay continuous across the wrap, with the same content every
  lap (a loop renders identically from lap 1 — the region has no beginning).
- While a section loops, a clip starting at or after the section's end stays
  silent until the section's count completes (`forever` sections: never); its
  content resumes with the later linear walk.
- The session `position` reported by status and `position` events is the
  cycling position while a section is active (inside `start..=end`), and the
  linear walk position otherwise; `send stop` reports the same.
- Regions apply to playback sessions only — a take plays clips at their
  absolute positions, never wrapped (looped-take transport is a later epic),
  and takes never validate loops.

## Example
```
playback.loops: [{start:{audio:0}, end:{audio:480000}, repeat_count:"forever", enabled:true}]  # 0..10 s @ 48k
session position 479500..480499 crosses the boundary
  -> sink block = frames 479500..479999 + frames 0..499        # one block, no gap
carma status while looping        -> {"state":"playing","position":<0..480000 cycling>}
playback.loops[0].enabled=false   -> position 600000 renders silence, no wrap
a clip starting at/after region.end -> silent while the section loops (forever: never)
playback.loops: [{start:{audio:0}, end:{audio:480000}, repeat_count:"3", enabled:true}]
  -> the section plays 0..480000 exactly 3 times, then position grows past 480000
```

## Out of scope
Loop regions on takes, editing regions while a session runs (re-read is a later
epic), the click line in playback sessions.

## Requirement confirmation
Confirmed with the session owner on 2026-12-11, before implementation:

- Looping sections: the session walks linearly; each enabled region is a
  section cycling inside `[start, end]`; `"forever"` never leaves; an integer
  count `N` = `N` total passes, then linear onward. Sections are played in
  document order; more than one enabled region is supported.
- The wrap is cycle-invariant: the same content every lap including the first
  (lap 1 already contains a crossing clip's overhang) — confirmed explicitly.
- While a section loops, only clips starting inside it play; a clip starting at
  or after `region.end` is silent during the loop and resumes with the later
  linear walk (never, for `forever`).
- Reported position: cycling inside the active section while it loops; linear
  walk position otherwise; `send stop`/status/`position` events all agree.
- Takes are untouched: clips at absolute positions, loops ignored and not
  validated (not even malformed ones).
- Validation (playback plan only, fail-fast before anything starts):
  `repeat_count` must be the string `"forever"` or an integer `>= 1` (anything
  else — absent, 0, junk — errors); `end` strictly greater than `start`;
  enabled regions must not overlap. Disabled regions (`enabled: false`) are
  ignored entirely, no validation. An absent `enabled` counts as enabled.
- A section starting at `start > 0`: the session plays `0..start` linearly
  once, then loops `[start, end)` — the same rule everywhere.

## Done when
- A window crossing the boundary contains exactly the region tail followed by
  the region head, contiguous in one `play`ed block.
- A 0.5 s looping region over several seconds of fake-sink playback cycles the
  source exactly (sink frame count == source frames × cycles) with no drift.
- `repeat_count: "forever"` never leaves the section; `repeat_count: 3` plays
  the section exactly 3 times then continues linearly; disabled regions never
  wrap; overlapping or malformed enabled regions fail fast at plan time.
- Scenario titles:
  - Position and `position` events report the wrapped value inside a loop.
  - A clip straddling the wrap point stays continuous (no restart click at the wrap).
  - A take with the same document plays clips linearly, ignoring regions.
  - Two sections with integer repeat counts play in document order and continue linearly after.
  - `repeat_count: "3"` cycles the section 3 total passes, then the position grows past the end.
