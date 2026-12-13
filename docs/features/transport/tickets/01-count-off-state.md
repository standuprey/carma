---
id: "01"
title: Expose count-off as a transport state with restart and no-WAV abort
kind: AFK
blocked_by: ["00"]
touches: [engine, daemon, protocol]
verify: cli
unsafe_with: []
---

## Outcome
A recording take now has a real `idle → count-off → recording` transition. For the count-off
pre-roll window (`recording_offset` frames, `metronome.count_off_bars`), the daemon reports
`state: count-off`; once capture splits, it reports `recording`. Re-issuing `record` during
count-off restarts the count-off from frame 0; issuing `stop` during count-off aborts the take and
leaves **no WAV file** (today an aborted take finalizes a partial/empty file).

## Scope
- Engine: expose whether capture has started (e.g. a `capture_started` / offset-reached flag beyond
  `session_frames`), so the daemon can tell count-off from recording. Provide a way to abort a take
  during pre-roll without finalizing a file (drop the open recorder / remove the partial file).
- Daemon `status`/`state` event: `count-off` while `session_frames < recording_offset`, `recording`
  once at/after the offset; position events already include count-off pre-roll.
- `record` during count-off: stop the pending take (no WAV), re-plan a fresh take at frame 0 and
  restart its count-off.
- `stop` during count-off: abort, no take file, `state: idle`; report the abort distinctly from a
  normal take end.

## Example
```text
carma send record       # state: count-off (pre-roll clicks, capture not started)
carma status            # { state: "count-off", position: <small>, take: { out: ... } }
# once capture begins
carma status            # { state: "recording", ... }

carma send record       # during count-off: count-off restarts at frame 0, no leftover WAV
carma send stop         # during count-off: session aborts, no take file written, state idle
```

## Requirement confirmation

Confirmed 2026-12-13 (session owner done over chat; all three settled with recommended choices):

- Stop during count-off is a successful stop, not an error: the daemon empties the
  slot, broadcasts `state: idle`, and reports the abort distinctly as
  `{"aborted": "count-off"}` in the stop `ok` result (parallel to
  `{"written_frames": N}` for a normal take end).
- A `record` restart re-broadcasts `state: count-off` so subscribers see the new
  take's pre-roll; the restart response itself stays `{out: ...}` like any record.
- Abort means literally no WAV on disk: the engine drops the open recorder
  without `finalize` and removes the partial file (the 44-byte placeholder header
  vanishes too). No placeholder kept.
- `state: recording` is announced once when the take reaches its capture offset
  (the supervisor detects the count-off → recording edge); a take with
  `count_off_bars = 0` is `recording` immediately and no count-off event is emitted.

## Out of scope
- `pause` during count-off (refused; ticket 00).
- `move` during count-off (refused; ticket 02).
- Any change to where a normal take's WAV is written or its capture split.

## Done when
1. Headless: starting a take with `count_off_bars > 0` reports `state: count-off` first, then
   `recording` at the offset; `status` position includes the pre-roll frames.
2. `carma send record` during count-off restarts the count-off at frame 0 and leaves no WAV file on
   disk.
3. `carma send stop` during count-off aborts with `state: idle` and writes no take file.
4. A take that completes normally still writes a correct finalize WAV (unchanged).
5. fmt + `cargo test` green.