# Backlog

Unticketed future epics, kept outside `docs/features/` (those are approved plans).
Each entry is a trace: the desire, why, and the constraints the code currently
imposes, so a later planning session starts from facts.

## Epic: a mechanism to interact with recording and playback streams

We want a live control surface over an audio stream — interact with the capture
stream or a playback stream during a take, and most immediately react to edits
to the project file (`project.json`) while `carma record` is running (update the
metronome/tempo/meter, change the output route) instead of only at plan time.

### Why
- Today `project.json` is read exactly once, in `engine::plan_record`
  (`config::FileConfig::open`, then `click_line_from_file` builds one `ClickLine`
  from the metronome/tempo/meter maps). Everything else during a take is fixed.
- The record worker (`engine::start`) mixes the registered playback lines into
  the sink each quantum and never re-reads config; the per-beat indicator is
  handed the `ClickLine` by reference at start.

### What the next epic will need
- A file watcher for `project.json` during a take (mtime poll or `notify`),
  marshaling changes into the engine's shared `Arc<Mutex<playback|sink>>` state
  at a quantum boundary.
- Rebuilding the metronome line live. **Hard part:** `ClickLine` schedules beats
  from frame 0 on an absolute sample timeline; a mid-take bpm/meter change needs
  the new line re-based so its change points land on the current beat.
- Swapping the output sink: structurally possible (`sink` is already
  `Arc<Mutex<Box<dyn OutputSink>>>`), but queued clicks drain to the old sink.
- The indicator coupling (`wait_for_stop_with_beats` takes the line by value /
  reference) must become shared state to stay in sync.
- A decision on take-over semantics: new tempo effective instantly, at the next
  beat, or at the next bar.

### Constraint from the current layers
- Capture-input re-routing mid-take is the separate hot-swap follow-up (stable
  device `key` + change notifications are already in `audio-io`), strictly
  harder than output because `source` is fixed at start on the worker.

### Status
Playback streams do not exist yet; they are the subject of this upcoming epic.