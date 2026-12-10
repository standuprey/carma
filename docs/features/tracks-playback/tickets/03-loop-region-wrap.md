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
In playback sessions, each enabled `playback.loops` region wraps the session
timeline seamlessly: a render window that crosses the region's end frames
the tail followed immediately by the region's head as one contiguous sink
block — no gap, no extra silence, no sample drift — and the wrap follows the
same rule independent of where the session position is. Record takes stay
linear: loop regions never wrap a take.

## Scope
- Playback-session position wraps inside `region.start..=` `region.end` for
  every enabled region (`repeat_count: "forever"`; an integer repeat count or
  any other value still fails fast — only `"forever"` is supported),
  `enabled: false` regions are ignored entirely.
- A window straddling the boundary renders `[pos, end)` then
  `[start, start + remaining)` into the same sink block; clips whose content
  crosses the boundary stay continuous across the wrap.
- The session `position` reported by status and `position` events is the
  wrapped position (cycles 0..end inside a loop).
- Regions applied to playback sessions only — a take plays clips at their
  absolute positions, never wrapped (looped-take transport is a later epic).

## Example
```
playback.loops: [{start:{audio:0}, end:{audio:480000}, repeat_count:"forever", enabled:true}]  # 0..10 s @ 48k
session position 479500..480499 crosses the boundary
  -> sink block = frames 479500..479999 + frames 0..499        # one block, no gap
carma status while looping        -> {"state":"playing","position":<0..480000 cycling>}
playback.loops[0].enabled=false   -> position 600000 renders silence, no wrap
a clip positioned beyond region.end -> never sounds (only the region cycles)
```

## Out of scope
Integer repeat counts, loop regions on takes, editing regions while a session
runs (re-read is a later epic), the click line in playback sessions.

## Done when
- A window crossing the boundary contains exactly the region tail followed by
  the region head, contiguous in one `play`ed block.
- A 0.5 s looping region over several seconds of fake-sink playback cycles the
  source exactly (sink frame count == source frames × cycles) with no drift.
- Disabled regions never wrap; `repeat_count: 3` fails fast.
- Scenario titles:
  - Position and `position` events report the wrapped value inside a loop.
  - A clip straddling the wrap point stays continuous (no restart click at the wrap).
  - A take with the same document plays clips linearly, ignoring regions.
