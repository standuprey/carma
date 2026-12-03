# carma — project file & metronome (v1)

## 1. Outcome

carma gains a project file and a metronome. `carma create` scaffolds a project
folder containing `project.json` with defaults and auto-populated input/output
ports; `carma devices` lists inputs and outputs as JSON; `carma config get/set`
read and write any JSON path in the file. `carma record` runs inside a project:
it selects its capture from `ports.inputs`, writes the take to the project's
`media/` folder, and — when enabled — plays a sample-accurate metronome routed
to a project output port, printing a live per-beat `.`/`|` indicator. The
project file is the single source of routing truth.

## 2. Goals / non-goals

Goals
- `carma create <path> <name>` scaffolds `<path>/<name_slug>/project.json` with
  defaults and auto-populated `ports.inputs`/`ports.outputs`, and fails if the
  target directory exists and is non-empty.
- `carma devices` emits JSON `[{name, direction, hardware_channels}, ...]` (no
  `id`) that can be pasted into a project's `ports`, with ids generated at
  create time.
- `carma config get [<path>]` (whole file when no path) and
  `carma config set <path> <value>` edit the file using dot+index JSON paths;
  both error when the file is absent. No schema validation; writes stay valid JSON.
- `carma record` (no `-d`): input from `ports.inputs` via `-p <id>` (default
  first), output to `<project_dir>/media/`, errors outside a project.
- A sample-accurate metronome driven by `metronome.*`, `tempo[0]`, `meter[0]`,
  routed by `metronome.output.port` id to a `ports.outputs` device; the click
  is never recorded; count-off pre-roll auto-starts recording; a live `.`/`|`
  per-beat indicator is printed.

Non-goals (this epic)
- `playback`, `sources`, `tracks`, `buses`, `loops` from the full project draft:
  not parsed or used.
- Multiple tempo/meter changes over time; only `tempo[0]` and `meter[0]` are
  used. `ticks_per_second` / `subdivisions_per_quarter_note` are stored but unused.
- Recording the click into the WAV; TUI/GUI; MIDI; effects/plugins.
- `carma create` overwriting or modifying an existing non-empty project dir.

## 3. Decisions

- **Project = a folder with `project.json`.** Commands resolve it as
  `./project.json` in the current directory by default, or the `-c <file>`
  override on `config` and `record`. Reason: per-project state lives with the
  project, matching a DAW layout; no remembered-project state.
- **`carma create` slug rule**: lowercase, spaces→underscore, non-alphanumeric /
  underscore stripped (`"Good Carma"` → `good_carma`). Fails only if the target
  dir exists and is non-empty (an empty or absent dir is fine). Reason:
  deterministic, safe scaffolding.
- **`folder` field = the project directory** (the dir containing
  `project.json`). Recordings default to `<project_dir>/media/` (created on
  demand); `-o <file>` overrides the filename. Reason: relative paths resolve
  from where the file lives.
- **`carma devices` emits no `id`**; ids are generated at `carma create`.
  Reason: devices are hardware facts; ids are project-local routing.
- **`carma create` populates both `ports.inputs` and `ports.outputs`** from
  device enumeration and sets `metronome.output.port` to the first output
  port's id. Reason: a usable project out of the box.
- **`config` is a thin JSON editor**: no schema validation, only valid JSON on
  write; `get` and `set` both error on a missing file. Reason: validation
  belongs to consumers; only `carma create` creates the file.
- **Port-by-id routing is in scope**: `metronome.output.port` must resolve
  against `ports.outputs`; an unresolved/missing id fails fast at record start
  rather than falling back to a default device. Reason: explicit routing is the
  point of ports.
- **`carma record` drops `-d`**: capture comes from `ports.inputs` via `-p
  <id>`, defaulting to the first input port; a mono port maps to L with R
  silent. Reason: the project file is the single routing source.
- **Metronome**: sample-accurate from `tempo[0].bpm` (beat period =
  `sample_rate × 60 / bpm`); the downbeat is every `meter[0].numerator` beats;
  `first_beat` vs `other_beats` differ in frequency and gain; the click is sent
  only to the output (never into the WAV); a `count_off_bars > 0` pre-roll plays
  then auto-starts recording; `.` prints for other beats and `|` for the downbeat.
- **Output carries only the rendered click** (never the live input); the
  performer uses the device's own direct monitoring for a zero-latency
  pass-through, avoiding software-monitor latency and double-hearing when the
  hardware direct monitor is also on. Reason: software input monitoring adds a
  buffered delay layered under the hardware pass-through.

## 4. Module map

| touches key | Code / artifact paths | Responsibility | Depends on | New or existing |
|---|---|---|---|---|
| `interfaces` | `crates/interfaces` | Declares `Config`, `Metronome`, and the output-sink trait; extends `Device` and the device listing with direction and hardware channels. No logic. | none | existing |
| `config` | `crates/config` | `project.json` load/save and get/set JSON-path operations; `carma create` scaffolding. | `interfaces` | new |
| `metronome` | `crates/metronome` | Sample-accurate click synthesis and per-beat (downbeat/other) scheduling from tempo/meter. | `interfaces` | new |
| `audio-io` | `crates/audio-io` | Device enumeration with direction and hardware channels; a PipeWire output sink. | `interfaces` | existing |
| `clock` | `crates/clock` | Passive sample timeline anchoring metronome beats. | `interfaces` | existing |
| `engine` | `crates/engine` | Composes input + metronome + output mix for a take; resolves input/output ports; media-dir output. | `interfaces`, `clock`, `audio-io`, `recorder`, `metronome`, `config` | existing |
| `cli` | `crates/cli` | `create`, `config`, `record`, `devices` commands; `-c` flag; live per-beat output. | `interfaces`, `engine`, `config` | existing |

## 5. Scale and risks

Scale does not matter: single user, single device, ~1 GB/hour WAV; the only
unbounded-growth risk (disk-full on the take) is already handled by the
recorder. No deployed devices, migrations, protocols or configs to preserve;
greenfield. The semi-permanent artifacts are the new `interfaces` traits,
reviewed as real compiling code in ticket 00 rather than on paper. The riskiest
boundary is the PipeWire output sink and port-by-id resolution, which fails
fast rather than silently falling back.

## 6. Verification

- `cargo test`: `config` get/set round-trips and missing-file errors; `create`
  slug, idempotency and generated ports (against a fake device list);
  metronome beat timing (120 bpm → 24000-sample period) and downbeat cadence;
  port resolution including a fail-fast on an unresolved id; `record` writing to
  `media/` and honoring `-p`/`-c`.
- Automated: a metronome rendered through a fake output sink yields the
  expected beat samples; the click never appears in the recorded WAV.
- Human (ticket 04): real Scarlett + headphones — the click is synced to the
  tempo, the downbeat is distinct, audio routes to the resolved output port, a
  metronome take records correctly into `media/`, and `-d` is gone.
- No visual reference applies: this is a CLI, and its only "UI" is terminal
  text (the per-beat `.`/`|`), which is covered by the human step.

## 7. Follow-ups

- A stored record-input field in the project (currently a `-p` flag).
- Multiple tempo/meter changes over time; using `ticks_per_second` /
  `subdivisions_per_quarter_note`.
- `playback`, `sources`, `tracks`, `buses`, `loops`.
- TUI/GUI, MIDI, effects/plugins.