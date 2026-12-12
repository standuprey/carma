# History

Closed work, in build order. This is the decision trace for past epics, not a changelog.
Per-epic detail (spec, ticket status, verification, PRs) lives in `docs/features/<slug>/`
(`spec.md`, `progress.json`, `tickets/`).

## Exploration (pre-epic)

Before the epic roadmap existed, in one project file surface and one recorder:

- v0-recorder (2026-11, T2): Rust workspace, PipeWire behind `audio-io`, passive clock,
  ring-stream + control channel, engine facade, 24-bit WAV stereo. Details: `docs/features/v0-recorder/`.
- v1-project-metronome (2026-11, T2): project file surface (`create`, `devices`, JSON
  `config get-set`), sample-accurate metronome routed to a project output port during record,
  per-beat indicator; `record -d` dropped. Details: `docs/features/v1-project-metronome/`.
- v1-metronome-tempo-meter (2026-12, T0): click follows the full `tempo[]` / `meter[]` maps —
  tempo steps at `at.beats` boundaries, meter at `at.beats` redefines the downbeat; maps sorted
  ascending or fail fast; `--bpm` forces constant tempo and ignores the maps.
  Details: `docs/features/v1-metronome-tempo-meter/`.
- pipewire-session (2026-12, T0): `audio-io` owns one long-lived PipeWire session on a worker
  thread, with an event-driven cached device snapshot and a stable `Device` key; the engine
  routes through it. Details: `docs/features/pipewire-session/`.

## Daemon the engine (closed 2026-12-10)

Everything runs through one long-lived process and a socket; the CLI becomes a thin client.

- `carma daemon` owns a `CarmaEngine` plus its project context; signal handling moved out of the
  per-invocation CLI flow.
- JSONL control socket at `$XDG_RUNTIME_DIR/carma/<slug>.sock`; envelope `{v, id, type, cmd}`,
  responses echo `id`, sync errors as `err` responses.
- Event stream, per-connection opt-in subscribe: `state`, `position` (~20 Hz), `hotplug`,
  `error`; async failures surface as `event:error`, not eprintln.
- `carma send <cmd>` thin client and `carma status` snapshot command; both fail fast without a daemon.
- Transport position, current take, and any trips live in daemon memory — never in project.json.
- Existing `record` and `metronome` subcommands keep working in parallel.
- Useful operational facts: `config set` writes JSON paths (`tempo[0].bpm`), bare non-JSON values
  as strings; `send record -p <port>` selects the captured input port. Scarlett verification
  procedure: `docs/verify_daemon_scarlett.md`.

Details: `docs/features/daemon/`.

## Tracks and loops playback (closed 2026-12-12)

Track/clip playback from project.json, with seamless loop regions, run through the daemon session
slot (the metronome's click line coexists as the shared clock/aligned lines).

- Document track surface on the audio-tick grid: `sources`/`tracks`/`buses`/`playback` with
  `ticks_per_second` 282240000 and `subdivisions_per_quarter_note` 960; `create` scaffolds it
  empty with a Master bus routed to the first output port.
- `carma import` decodes mp3/ogg/flac/aiff and converts audio into `media/` as 48 kHz 24-bit WAV,
  registering each as a source; a wav crate split from the import crate.
- `carma send play` renders clips into the output sink on wall clock; `playback.loops` regions
  cycle forever or an integer repeat count, wrapped seamlessly (a window crossing the section end
  plays the tail then the head in one contiguous block, no gap, silence or drift), and
  status/position report the folded cycling position; takes stay linear.
- Recording mixes the click line and loop bed into the take while the WAV captures input only;
  live position events and `send stop` end the session cleanly.
- Fake surface (`CARMA_DEVICES=fake` / `CARMA_CAPTURE=fake`) keeps loop playback and the whole
  timeline testable headless.
- Scarlett run sheet verifies: seamless loop wrap with no seam click, instant repeat play, take
  mixing with an input-only WAV, clean idle stop.

Details: `docs/features/tracks-playback/`.
