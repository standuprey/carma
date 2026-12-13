---
id: "00"
title: Append a sources entry when a daemon take finalizes
kind: AFK
blocked_by: []
touches: [daemon-session, config-write]
verify: cli
unsafe_with: []
---

## Outcome

When a daemon take (`send record` → `send stop`) finalizes with `written_frames > 0`,
the daemon appends one `sources[]` entry to `project.json` referencing the recorded WAV.
The append is announced to subscribers as the existing `config` event with effect
`Staged`; it never re-plans the engine. `config set` and `import` keep working, and
all three writers serialize their `project.json` writes so no write is lost.

## Scope

- In the daemon's take-finalize path (`session_stop`, `TakeKind::Recording`), after a
  clean `engine.stop()` with `written_frames > 0` (count-off abort and disk-full partial
  are skipped: no entry), append one `sources[]` entry:
  `{ id: slugify(take stem, with -N dedup), path: project-relative media/take_....wav,
  sample_rate: 48000, channels: 2, frames: written_frames }` — identical in shape to an
  `import` entry.
- This write goes through the same `config set` code path (a project-write helper in the
  config crate), serialized by an advisory `flock` on a separate lock file
  (`.project.lock`), never on the renamed `project.json` target.
- All three `project.json` writers acquire that lock: CLI `config set`, `import`, and the
  daemon append (read fresh → modify → atomic save → release). Lock acquisition failing
  is handled without corrupting the file.
- Broadcast the appended key (e.g. `sources[N]`) as a `config` event with effect
  `Staged`; no new protocol event, no engine replan.

## Example

```text
# before project.json
"tracks": [], "sources": []

carma send record -p <inst_line_input_id> -c project.json   # take runs a few seconds
carma send stop -c project.json -> {"written_frames": 4667648}

# after project.json
"tracks": [], "sources": [
  {"id": "take_20261214_101112", "path": "media/take_20261214_101112.wav",
   "sample_rate": 48000, "channels": 2, "frames": 4667648}
]

# subscribers receive: {"type":"config","key":"sources[0]","effect":"staged"}
# count-off abort -> {"aborted":"count-off"}, no sources entry
```

## Out of scope

Auto-track/clip creation (source only, no `tracks[]` change). Live-apply of `sources`
on the engine. Standalone `carma record` (non-daemon CLI path) unchanged. Source
cleanup/dedup across takes. A daemon-internal write queue (CLI persistence stays
daemon-optional).

## Done when

- A daemon take that finalizes with `written_frames > 0` results in exactly one new
  `sources[]` entry in `project.json`, shaped like an `import` entry, pointing at the
  recorded WAV; a follow-up `config get sources` shows it.
- A count-off abort and a disk-full partial take append nothing.
- The append broadcasts a `config` event with effect `Staged` and does not re-plan a
  running session.
- `cargo test` passes; a daemon-level test covers the append, the skip paths, and that
  a concurrent `config set` plus the append do not lose a write (lock held correctly).
- CLI `config set` and `import` still save the document with no daemon up.

## Requirement confirmation

Confirmed in the ticket-start interview:
- **Append failure (Q1)**: if the source-append write fails after the take finalized,
  `send stop` still answers Ok with `written_frames`, and a broadcast `error` event says
  the take file was saved but not added to the project. The failure never fails the stop.
- **Registration scope (Q2)**: a take is registered only when its `out_path` lands inside
  the project's `media/`. A take written outside `media/` (an `-o` override) registers
  nothing — skipped silently.
- Both skip paths (outside-media, count-off abort, disk-full partial) append no source.
- Serialization is the cross-process `flock` on a separate `.project.lock`, not a
  daemon-internal queue; `config set`/`import` still work with no daemon up.