## 12. Portable device ports and bindings

Projects route by create-time port entries (`ports.inputs`/`ports.outputs` UUIDs + device names),
so a project shared with another machine breaks when the device names differ and its routing goes
stale. Move machine device identity out of the project into a local binding catalog; projects
reference logical aliases only, with no legacy UUID resolution.

- Machine-local catalog `~/.carma/devices/ports.json` (under `$CARMA_DATA_DIR` when set): top-level
  `inputs` and `outputs` maps from alias to binding `{device_key, device, channels}`. `device_key`
  is `audio-io::Device::key` (stable `object.path`, else node name); `device` is display only;
  `channels` is a 1-based integer array subset of the device's `hardware_channels`. Only hardware
  inputs and outputs are bindable — monitors are derived, never catalog entries. A missing file is
  an empty catalog.
- The catalog is written only by explicit `carma port bind|unbind` commands (atomic write + lock),
  never by `carma devices`, the daemon, hotplug or `create`; discovery stays live at plan time.
  `carma devices` stays read-only JSON, gaining `key` on every entry and `monitor_of` on monitor
  entries (the sink device's `key`).
- CLI: `carma port list` prints the catalog JSON; `carma port bind input|output <alias> --device
  <selector> [--channels 1,2]` resolves the selector against live hardware devices of that
  direction via the same endpoint as `carma devices` (stable key, or name/description), defaults
  channels to all of the device's `hardware_channels`, rejects empty/non-subset channels, overwrites
  an existing alias, errors with live candidates on no/ambiguous match, and writes the resolved
  device key; `carma port unbind <alias>` errors on an unknown alias. All three print the resulting
  catalog JSON. Binding a monitor as an input is refused with a hint to capture via its output
  alias. There is no auto-bind command.
- Project documents reference logical aliases only: `ports.inputs`/`ports.outputs` entries are
  `{alias}` objects and routing keys hold alias strings. `create` writes one input alias `in` and
  one output alias `out` without enumerating devices; no monitor entries in `ports.inputs`. Legacy
  UUID `ports.*` projects are not supported and there is no migration.
- Plan-time resolution: only device-opening plans resolve referenced aliases (`record`,
  `metronome`, `play`); offline `render` stays device-free and never reads the catalog. A missing
  alias or missing `device_key` is a hard error naming the alias, its route and live hardware
  candidates (key + description), never a name fallback or implicit single-device substitution.
  Unused project aliases do not fail an unrelated plan.
- Take capture selectors (`record -p` / `send record --input-port`) accept an input alias (hardware
  capture) or an output alias, which captures that sink's monitor. Output alias resolves to the
  live sink through the catalog `device_key`, then to its monitor through a new `monitor_of`
  relation on `audio-io::Device` set where monitors are classified (fake surface included), not by
  parsing `system: <sink> (monitor)` descriptions. An alias present in both directions is an
  ambiguity error, never silent precedence; a missing sink at use time errors naming the output
  alias. Default take input is the first `ports.inputs` alias.
- Binding/remap is a frontend action: the frontend calls `carma devices` and `carma port
  list|bind|unbind` directly (no new daemon protocol this epic). Changes take effect at the next
  plan/session, never mid-session.
- Out of scope: track-level recording input fields, an always-present virtual sink for system
  capture without hardware, portable `folder`/`instruments[]` paths. Boundary: binding/remap is
  machine-local user state, not covered by project history.

## 13. Frontend proof and protocol hardening

The CLI is the only frontend. The protocol shell is in place: versioned v1 JSONL envelope
(`{v, id, type, cmd}`), `subscribe` with known event names (`state`, `position`, `error`,
`hotplug`, `config`, `reload`), sync `err` responses echoing `id`; contract docs in
`crates/protocol`. Scarlett run sheets live under `docs/tests/` numbered by epic (01 project-metronome, 02 daemon, 03 tracks-playback, 04 live-document-application, 05 transport-state-machine).

Remaining:

- Build a second frontend (TUI or external web/JS) vibe-coded against the protocol in a day — the
  thesis test. CLI stays the reference frontend.
- Harden the protocol from real client use: documented error codes (today errors are free-form
  strings), one doc entry per message, the JSONL readline pattern as reference py/js snippets.
- Acceptance gate: record a real take with the Scarlett through daemon + a non-CLI frontend, daily.

The prompting epic's assistant is a mode of this frontend, not a new binary.

## 14. carma wav: waveform editor

A stand-alone CLI (no daemon, no device — like `carma import` and `carma render`) for waveform
editing, and the document that defines the LLM contract.

- `carma wav apply <src> <dst> <ops.json>` — a deterministic single pass over a new output
  file; never edits in place. `<src>` may itself be the output of a prior apply, so edits chain.
- Op language over sample-frame regions: each op is `{op, region, params}` where a region is
  `{start, end}` in frames or `ref: <name>` pointing at a prior op's named output. Any op may
  carry a `name`, making its result addressable — ops compose, results feed results (the
  morphing power), no intermediate temp files.
- v1 op set: `normalize`, `gain`, `fade`, `trim`, `reverse`, `slice`, `pitch-shift`,
  `time-stretch`, `mix`, `replace`, plus `fn` — a per-sample expression over a region,
  deterministic and bounded, the sample-level surgery primitive (LLM-authored the way
  generated fixtures are: a formula, never a literal value list). Boundary: every op is
  deterministic given (src, ops document) — reruns are byte-identical, malformed ops error
  naming the op index, writes are atomic like `config set`.
- Generation vs editing are not symmetric: a generated file's formula is its own source of
  truth, while editing existing recorded audio is perception-blind to the LLM — the
  high-level ops (pitch-shift, time-stretch, mix) carry the perception, the LLM composes
  them and confirms by ear on the rerun.
- The ops.json document is the LLM contract: designed to be generated by a model, verified by
  rerun byte-identity, and the prompting epic's assistant shells out to it. Nothing AI-shaped inside the tool.

## 15. carma sampler

Slices a wav into individual sounds and maps them onto a playable instrument — built as the
second in-repo CLAP instrument, not a native voice.

- The sampler is a CLAP instrument on the same `clack` bindings as the instruments epic's tone-clap test,
  registered through the `instruments[]` registry (`instruments[]`, `channel.instrument`) like any
  plugin: no parallel native path, it drops into the host seam, and it's LLM-addressable
  through the document.
- Slicing authoring: automatic transient detection proposes slice points; the user moves and
  deletes them before committing. Every cut is click-free — it lands on the nearest zero
  crossing or gets a short (ms-order) fade at the boundary, per slice.
- The slice map and keymap are the instrument's state: structured JSON in the document (an
  extension of the registry entry), handed to the plugin at activate — `config set`-able,
  applied at the next plan like the registry, never an opaque plugin blob.
- Output: slice boundaries + the instrument entry; sliced audio may be written to `media/` as
  sources so the wav editor can further process them.

## 16. Hum to midi

- Offline analysis only, monophonic input (a hum): a recorded take or wav in the project is
  analyzed into note events and lands as a midi clip on a target track. No live analysis.
- Notes are quantized before they land — this epic eats the "midi track quantization" misc item.
- Reuses the midi clip surface (history epic 7, MIDI tracks and virtual keyboard) and the pitch DSP groundwork from the wav epic.
- Non-quantized editing and polyphony are explicitly out of scope.

## 17. prompting: the frontend assistant

- A mode of the frontend-proof epic's frontend, not a new binary: reads project state, you prompt an action, it
  runs through the same protocol/CLI surface the UI uses.
- Two modes: `/execute <prompt>` attempts the action directly and asks a clarifying question
  when the intent is ambiguous; otherwise a conversational propose → confirm → run loop. No
  silent side effects.
- The tool surface it drives are the deterministic contracts built earlier: `config set`, wav
  apply, `note`/`autom`, `create`, `render` — no daemon changes, no engine AI.

## 18. Misc backlog (rolling)

No project of its own: items ship as their own small T0/T1s, or move into a natural home in an
earlier epic when one appears. Currently:

- `config set` schema validation: typed checks before the write (e.g. `tempo[0].bpm` must be a
  positive number, track shapes valid) instead of blind JSON-path writes.
- Live waveform event during recording: the daemon streams partial take frames or a probe event
  so a frontend can draw the wave as it records.
- Gain event for midi and audio so the front end can build vu-meter. Any track playing or any active input should emit the event
