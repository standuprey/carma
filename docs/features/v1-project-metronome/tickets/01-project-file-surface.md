---
id: "01"
title: "carma create, carma devices JSON, and carma config get/set"
kind: AFK
blocked_by: ["00"]
touches: [config, audio-io, cli]
verify: cli
unsafe_with: []
---

## Outcome
A user can scaffold a project and edit it: `carma create <path> <name>` builds a
project folder with a populated `project.json`, `carma devices` lists
inputs/outputs as JSON, and `carma config get/set` read and write any JSON path.

## Scope
- `carma devices` emits JSON: `[{name, direction, hardware_channels}, ...]` (no
  `id`), from PipeWire enumeration; `direction` is `input` or `output`.
- `carma create <path> <name>`: slug = lowercase, spaces→underscore,
  non-alphanumeric/underscore stripped; creates `<path>/<name_slug>/project.json`
  with the base defaults and `folder` = that project dir; fills `ports.inputs`
  and `ports.outputs` from device enumeration with generated UUID ids; sets
  `metronome.output.port` to the first output port's id. Fails if
  `<path>/<name_slug>` exists and is non-empty.
- `carma config get [<path>]` and `carma config set <path> <value>`: dot+index
  paths; values parsed as JSON; `get` with no path returns the whole document.
  Both error if the file is absent. No schema validation; writes stay valid JSON.
- A global `-c <file>` flag on `config` (default `./project.json`).

## Example
```text
$ carma devices
[{"name":"Scarlett ... Input 2 Inst/Line","direction":"input","hardware_channels":[2]},
 {"name":"Headphones","direction":"output","hardware_channels":[1,2]}]

$ carma create ~/projects "Good Carma"
-> ~/projects/good_carma/project.json  (folder: "~/projects/good_carma",
   ports.outputs[0].id = <generated>, metronome.output.port = that id)

$ carma config set tempo.0.bpm 132.0
$ carma config get tempo.0.bpm
132.0
$ carma config get tempo
[{"at":{"beats":0},"bpm":132.0}]
```

## Requirement confirmation

Confirmed with the ticket owner (interview, then explicit confirmation):

- **Base `project.json` defaults** (`carma create` writes these, then adds
  `folder` = the project dir and a populated `ports`):
  `format` `"carma.project"`, `version` `{"major":1,"minor":0}`, `sample_rate`
  `48000`, `ticks_per_second` `48000`, `subdivisions_per_quarter_note` `64`,
  `metronome` `{enabled:false, count_off_bars:1, first_beat{880/0.8},
  other_beats{440/0.6}, output{port:null}}`, `tempo[0]` `{at.beats:0, bpm:120.0}`,
  `meter[0]` `{at.beats:0, numerator:4, denominator:4}`.
- **`hardware_channels` is an array of channel indices** in `carma devices` JSON
  (e.g. stereo → `[1,2]`). The `Device` type / PipeWire enumeration change to
  carry that channel-index list (approved interface change; it lives in
  `audio-io`, a touched crate).
- **No-PipeWire behaviour**: `carma devices` fails loudly when the daemon is
  unreachable; `carma create` still scaffolds the project with empty ports.
  A fake device enumeration hook (env-gated, mirroring `CARMA_CAPTURE=fake`) is
  used by the subprocess scenarios so they run without hardware.

## Out of scope
Metronome rendering, port resolution, record rewiring, validation of project
schema, overwriting an existing non-empty project dir.

## Done when
- `carma devices` prints the JSON list with direction and hardware channels and
  no id.
- `carma create` produces the exact base `project.json`, a correct slug, and
  populated ports; a second create into the same non-empty dir fails; an empty
  or absent dir succeeds.
- `carma config set` then `carma config get` round-trip a value; `get` with no
  path returns the whole document; both commands error on a missing file; a set
  that would produce invalid JSON is rejected.
- Scenarios:
  - Creating "Good Carma" at a path yields `good_carma/project.json` with
    `folder` = that dir and `metronome.output.port` pointing at the first output port.
  - `set tempo.0.bpm 132.0` then `get tempo.0.bpm` returns `132.0`; the file
    still parses as JSON.
  - `config get` with no `project.json` (and no `-c`) exits with an error.