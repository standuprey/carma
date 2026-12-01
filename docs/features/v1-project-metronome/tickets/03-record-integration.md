---
id: "03"
title: "carma record: project ports, media output, metronome, and per-beat indicator"
kind: AFK
blocked_by: ["00", "01", "02"]
touches: [engine, cli, audio-io, metronome, config]
verify: cli
unsafe_with: []
---

## Outcome
`carma record` runs inside a project: it selects capture from `ports.inputs`,
writes to `<project_dir>/media/`, and when the metronome is enabled it routes
the click to the resolved output port, mixes in the live input, and prints a
per-beat `.`/`|`. `-d` is gone.

## Scope
- `carma record [-p <input_port_id>] [-o <file>] [-c <file>]`: resolves capture
  from `ports.inputs` (`-p` or the first input port); a mono port maps to L with
  R silent; output defaults to `<project_dir>/media/` (created on demand) unless
  `-o` is given; errors outside a project or with no input ports.
- Input ports are looked up by id; a missing `-p` id fails fast.
- When `metronome.enabled`, resolve `metronome.output.port` against
  `ports.outputs`; a missing/unresolved id fails fast at record start. Open the
  output sink on that device's hardware channels and mix the live input with the
  click; the click is never recorded.
- Count-off pre-roll (from ticket 02) plays, then recording starts automatically.
- Live per-beat output: print `.` for other beats and `|` for the downbeat
  (flushed, no newline).
- `carma record` reads the project file strictly: a missing or malformed
  `tempo[0].bpm` / `meter[0].numerator` (and, when the metronome is enabled, a
  malformed `metronome.*` tone field) errors; the metronome simply defaults to
  off when the `metronome` block or `enabled` is absent.

## Example
```text
$ cd good_carma
$ carma record -p <input_port_id>
# metronome.enabled=true -> count-off clicks, then records while printing
#   .  .  .  |  .  .  .  |  ...
# writes good_carma/media/<take>.wav ; WAV contains input, never the click
$ carma record                        # metronome.enabled=false -> as before, but via project input
# unknown -d -> error (option removed)
```

## Out of scope
Real-hardware acceptance (ticket 04); device enumeration / `carma create` /
config surface (ticket 01); a stored record-input field; mixing/effects beyond
click + pass-through.

## Done when
- `carma record` with no project and no `-c` errors; with a project it resolves
  the input port and writes a valid WAV into `media/`.
- A `-p` id not present in `ports.inputs`, or a `metronome.output.port` not
  present in `ports.outputs`, fails fast at start with a clear message.
- With the metronome enabled (through a fake sink), the CLI prints `.`/`|` per
  beat with the downbeat distinct, and the take WAV contains no click.
- With the metronome disabled, recording behaves as today but via the project
  input port and into `media/`.
- Scenarios:
  - `record -p <id>` records that port; omitting `-p` uses the first input port.
  - A mono input port yields a WAV with signal on L and silence on R.
  - An unresolved `metronome.output.port` id aborts before any recording starts.

## Requirement confirmation
Confirmed by the user on 2026-11-30 (interview; recorded here for later sessions):

- **Capture cadence**: the count-off pre-roll plays first (its clicks are heard
  through the output but never written to the WAV); recording into `media/` and
  the per-beat `.`/`|` output begin only once the count-off bars complete. With
  `count_off_bars: 0` recording starts immediately at the first beat.
- **Default take name**: `<media>/take_<UTC-%Y%m%d_%H%M%S>.wav` so re-records never
  clobber; `-o <file>` overrides the full path.
- **Default output location**: `<config-file parent dir>/media/` (the `media/`
  folder next to `project.json`) unless `-o` is given; the `folder` field is not
  required for recording.
- **Strict project reads**: missing/malformed `tempo[0].bpm` / `meter[0].numerator`
  errors; `metronome.enabled` defaults to off when the block is absent. This
  diverges from an earlier ``defaults when absent'' reading and matches the
  existing standalone metronome reader's strict behaviour.
- **Output carries input + click**: with the metronome on, the output sink gets
  the live input mixed under the click (monitor + click); the take WAV carries
  only the captured input. With the metronome off, record behaves as before via
  the project input port.
- **Mono input**: a port with one hardware channel maps to L with R silent.
- `-o` paths stay relative to the process CWD (as today).