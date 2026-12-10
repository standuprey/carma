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
