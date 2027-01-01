# Sound, soundbank, plugin-chain and prompt-draft contract

Status: accepted 2026-12-27. Scope: contract decision only; this document
defines no production behavior.

## Existing seams used

- `project.json` is the project document; existing resources are project-local:
  `sources[]` relative to the project directory, `tracks[]`, `buses[]`,
  `instruments[]` (project-scoped CLAP note→audio instrument registry copied
  into `~/.carma/instruments/`), and `automation`.
- `FileConfig` writes are serialized by `config::with_project_lock` (sidecar
  `flock`, temp + fsync + rename, history archive). Catalogs use the same
  lock/atomic-write pattern per file.
- Audio is 48 kHz mono/stereo WAV; existing playback rejects non-48k assets at
  plan time and names the file/`carma import`.
- Existing `instruments[]` entries are note→audio CLAP instruments for midi
  tracks; they are not effect plugins and stay project-scoped.

## Global library

All reusable library assets live under the carma data root (`$CARMA_DATA_DIR`,
default `~/.carma`) in `lib/`:

```text
lib/audios/audios.json       + raw WAV files beside it
lib/sounds/sounds.json       + sound WAV files beside it
lib/soundbanks/soundbanks.json
lib/plugins/plugins.json     + .clap artifacts beside it
lib/plugins/drafts.json      + plugin source/build workspace if needed
```

Each catalog is a JSON object with one collection key (`{"audios":[...]}`,
`{"sounds":[...]}`, `{"soundbanks":[...]}`, `{"plugins":[...]}`,
`{"drafts":[...]}`). A missing file reads as an empty collection; its first
write creates it. Each file has its own sidecar lock and temp+fsync+rename
write; validation errors name the collection and entry. IDs are non-empty
strings without whitespace, unique within the collection; defaults are
`slugify(name)` + `-1/-2` dedup, explicit duplicates refused. Media/catalog
writes clean up new files on document failure and never overwrite an existing
file (basename `-1/-2` dedup).

### Audios (`lib/audios/audios.json`)

```json
{ "audios": [
  { "id": "rec_20261226_120000", "name": "Rec 2026-12-26", "path": "rec_20261226_120000.wav",
    "sample_rate": 48000, "channels": 2, "frames": 480000 }
] }
```

- Audios are raw audio items: imported/recorded takes, Rec audio editor items
  and chop sources. `path` is relative inside `lib/audios/` (no absolute path or
  `..`); the file must be a valid 48 kHz mono/stereo WAV, checked when used/
  planned, not by catalog read. Registration converts/copies external audio to
  48 kHz / 24-bit PCM WAV there (same rules as `carma import`).
- **Project sources remain in `project.json` for export.** `sources[]` entries
  are either a global reference `{ "id": "src-1", "audio": "rec_..." }` or a
  project-local entry `{ "id", "path", "sample_rate", "channels", "frames",
  "kind": "bass_take", ... }`. Clips keep referencing the local source `id`;
  config/playback resolves a library ref through the global audio catalog to
  its file. Existing path-only `sources[]` entries stay readable; new
  non-bass imports/recordings write global audios and append a project
  `{id, audio}` ref. An export bundles the resolved global audios referenced
  by `sources[]`; unknown audio fails naming the source id.

### Sounds (`lib/sounds/sounds.json`)

```json
{ "sounds": [
  { "id": "kick", "name": "Kick", "path": "kick.wav",
    "gain": 1.0, "note": 36 }
] }
```

- A sound owns its playable WAV file beside `sounds.json`: `path` is relative
  inside `lib/sounds/` (no absolute path/`..`), a valid 48 kHz mono/stereo WAV
  checked when used/planned. Sounds duplicate/modify/plugin-process
  independently from the raw audio they may originate from; no sound depends
  on an `audios[]` entry to resolve.
- `name` non-empty; `gain` finite `0.0..=4.0` default `1.0`; `note` is optional
  MIDI note `0..=127` set when pitch detection or the user knows the sound's
  native pitch. Pad playback uses `note` as the native pitch, defaulting to 60
  when absent.
- Registration/chop writes a new WAV under `lib/sounds/` via temp+sync+rename
  with basename dedup, never in place and never overwriting. Removing a sound
  removes key assignments referencing it in global soundbanks (reported by
  CLI); audio files and audios are untouched. Removing an audio does not
  affect sounds that were derived from it.

### Soundbanks (`lib/soundbanks/soundbanks.json`)

```json
{ "soundbanks": [
  { "id": "kit-a", "name": "Kit A", "type": "drum", "color": "blue",
    "keys": [
      { "key": 0, "sound": "kick", "gain": 1.0, "plugins": [] }
    ],
    "plugins": [] }
] }
```

- `name` non-empty; `type` exactly `"drum"` or `"pad"`; `color` lowercase palette
  token `[a-z][a-z0-9_-]*` default `"gray"`.
- `keys[]`: `{key, sound, gain, plugins?}`; `key` integer `0..=127` unique in
  the bank; `sound` names an existing `sounds[]` id; `gain` finite
  `0.0..=4.0` default `1.0`; mutations keep keys sorted ascending. Drum: each
  key triggers its sound at native pitch, `keys[].plugins` is that key's chain,
  bank `plugins` must be empty. Pad: every key references the same single
  sound (a second sound is a validation error naming bank/key), `keys[].plugins`
  must be empty, bank `plugins` is the global chain, and keys pitch the sound
  by `key - (sound.note ?? 60)` semitones. Empty soundbank legal.
- Soundbanks can act as playable instruments. A global bank stores no project
  instrument link: a project track/pad source chooses either a soundbank id
  (Drum or Pad) or a project `instruments[]` CLAP instrument id
  (`channel.soundbank` vs existing `channel.instrument`, mutually exclusive,
  validated at plan). Pads stay free to use any installed CLAP instrument
  without coupling the global bank to a project registry.
- Removing a soundbank leaves projects untouched; projects referencing a
  removed global id fail at plan naming the missing bank.

## Plugin catalog, instances and UI (`lib/plugins/`)

Plugins are global audio-effect CLAP processors, distinct from project
`instruments[]` (note→audio). A plugin definition is reusable in any soundbank
or project and is never attached to an asset until linked by a soundbank plugin
slot.

### Plugin definition (`plugins.json`)

```json
{ "plugins": [
  { "id": "attack-shaper", "name": "Attack Shaper",
    "artifact": "attack-shaper.clap", "derived_from": null,
    "ui": {
      "width": 240, "height": 160,
      "controls": [
        { "id": "attack", "type": "knob", "variant": "continuous",
          "label": "Attack", "x": 16, "y": 16, "param": "attack",
          "min": 0.0, "max": 1.0, "default": 0.25, "unit": "s" },
        { "id": "mode", "type": "knob", "variant": "selector",
          "label": "Mode", "x": 80, "y": 16, "param": "mode",
          "options": ["Off", "On"], "default": 1 },
        { "id": "scope", "type": "monitor", "label": "Scope",
          "x": 16, "y": 96, "width": 208, "height": 48 }
      ]
    } }
] }
```

- `artifact` is a `.clap` path relative inside `lib/plugins/` (no absolute
  path/`..`); missing/unloadable/effect-incompatible artifacts fail at
  plan/write validation naming plugin id and slot, never silently dropped.
  `derived_from` optionally names the plugin id a modified/duplicated plugin
  was based on.
- **Fixed panel:** every plugin UI has exactly `width: 240`, `height: 160`
  logical pixels. Layout grid is 8 px; all controls lie inside the panel with
  `x`/`y`/`width`/`height` multiples of 8, non-overlapping, unique ids. No
  arbitrary HTML/CSS, scrolling or resizing.
- **Predefined controls (v1):**
  - `knob` `variant:"continuous"` — fixed `48×64` rotary knob with label/value;
    `param` names a CLAP parameter id; finite `min < max`, `default` in range,
    optional `unit`. Continuous normalized value.
  - `knob` `variant:"selector"` — fixed `48×64`; `param` names a CLAP parameter
    id; `options` 2–8 strings (on/off is two options); `default` option index;
    maps stepped parameter to option index.
  - `monitor` — generic output-only canvas with explicit `x,y,width,height`
    (multiples of 8, min `48×24`, inside panel); no `param`; optional label.
    Plugin draws only into this fixed RGBA8 canvas (no host widgets/input);
    drawing is clipped to the monitor.
- Parameter controls must match parameters exposed by the `.clap` artifact;
  failures name plugin id, control id and parameter.

### Plugin instances (soundbank slots)

Every slot in `soundbanks[].plugins[]` (Pad global chain) or
`soundbanks[].keys[].plugins[]` (Drum per-key chain) is a **plugin instance
entry**:

```json
{ "slot": "plugin1", "plugin": "attack-shaper", "state": "activated" }
```

- `plugin` references a global `plugins[]` id (not `instruments[]`); `slot` is
  a non-empty label unique in its chain scope, default `plugin1`, `plugin2`, …
  (lowest unused positive integer). Order is array order.
- `state` is required and one of:
  - `activated`: validated and processing in the chain;
  - `ready`: validated but bypassed (loaded, inactive);
  - `loading`: plugin artifact not yet available/being prepared;
  - `failed`: artifact/parameter validation or load failed.
- Plan/reload: `activated` slots load and process; `ready` slots load and
  validate but bypass; `loading`/`failed` fail the plan naming bank/key and slot
  (never silent skip). Edits stage and apply at the next plan/`reload`.
- Transitions: `plugin add` sets `activated` by default (`ready` with
  `--bypass`) and requires the global plugin id to exist; `enable`/`disable`
  moves `ready` ↔ `activated`; `plugin refresh` validates each slot artifact:
  loadable keeps `activated`/`ready` (and `loading`/`failed` -> `ready`),
  missing artifact -> `loading`, failed load/params -> `failed`. A slot may be
  added before its artifact is ready and is then `loading`.

### Plugin drafts (multi-turn prompt work) (`drafts.json`)

Prompts are discussions with an LLM that eventually produce a reusable global
CLAP plugin; they are not one-shot requests attached to an asset and do not
store waveform edits. Core stores the **draft conversation** so a discussion is
resumable, inspectable and replayable; only an explicit apply turns it into a
plugin. A draft either starts a new plugin or bases a duplicate/modification on
an existing plugin id (`base_plugin`); the base plugin is never mutated.

```json
{ "drafts": [
  { "id": "draft-1", "name": "Attack Shaper", "base_plugin": null,
    "messages": [
      { "role": "user", "content": "make a short-attack saturator" },
      { "role": "assistant", "content": "Here is a candidate UI and behavior..." }
    ],
    "ui": { "width": 240, "height": 160, "controls": [] },
    "state": "discussing", "plugin": null, "error": null }
] }
```

- Fields: `id` (`draft-<n>` default, lowest unused positive integer), `name`
  non-empty, optional `base_plugin` referencing a global `plugins[]` id,
  ordered `messages[]` (`{role:"user"|"assistant", content}`) editable history,
  `ui` required fixed `240×160` manifest using the control types above, `state`
  `"discussing" | "building" | "failed" | "applied"`, optional `plugin` id once
  applied and optional `error`.
- Purpose of recording drafts: multi-turn discussion can be paused/resumed,
  inspected, edited and removed before anything becomes a plugin; a draft can
  duplicate/modify an existing plugin via `base_plugin` without touching that
  plugin; applying is an explicit side-effect boundary with no silent changes.
  The LLM itself and artifact compilation are separate from this contract.
- `apply <id> --artifact <path.clap>` validates draft name/UI/artifact
  (descriptor, effect ports, parameter match), copies artifact into
  `lib/plugins/` dedup, appends a new global plugin definition (`derived_from`
  = `base_plugin` when present), sets draft `state:"applied"` with `plugin` id.
  Invalid artifact/UI fails naming draft/artifact, changes nothing and leaves
  draft `state:"discussing"`. `apply` never mutates an asset or chain slot;
  assets link to plugins explicitly through soundbank plugin slots.
- `carma plugin duplicate <id> [--name <name>] [--new-id <id>]` copies a plugin
  definition/artifact to a new plugin id without a draft (a direct duplicate
  for immediate reuse); drafts use `base_plugin` when modification is wanted.

## CLI contract (direct writes, `-c/--config` where project-scoped, JSON output)

Library commands are global (no `-c`); project commands take `-c`:
- Audios: `carma audio add <name> <file> [--id <id>]`,
  `carma audio list|show <id>|remove <id>`;
  `carma import <file>... [-c]` converts into global audios and appends project
  source refs `{id, audio}`.
- Sounds: `carma sound add <name> <file> [--id <id>] [--gain <g>] [--note <0..127>]`,
  `carma sound set <id> [--name] [--gain] [--note <0..127>|--clear-note]`,
  `carma sound list|show <id>|remove <id>`,
  `carma sound chop <audio-id> <name> --start <frame> --end <frame> [--id <sound-id>]`.
- Project audio sources: `carma project_audio list|show <id>|remove <id>|link <audio-id> [-c]`
  and `carma project_audio split <input> --bar <n> [-c]`; standalone audio slicing stays on
  `carma audio split <input> --bar <n> [--bpm <bpm>]`. Legacy aliases: `carma bass list` and
  project-scope `carma audio split`.
- Soundbanks: `carma soundbank add <name> --type drum|pad [--id] [--color]`,
  `set`, `duplicate`, `remove`, `list`, `show`,
  `assign <bank> <key> <sound> [--gain]`, `unassign <bank> <key>`.
- Plugins: `carma plugin list|show <id>|remove <id>|duplicate <id> [--name] [--new-id]`,
  `carma soundbank plugin add <bank> --plugin <plugin-id> [--key <n>] [--slot <name>] [--bypass]`,
  `remove <bank> <slot> [--key]`, `enable|disable <bank> <slot> [--key]`,
  `refresh <bank> [--key]`.
- Prompt drafts: `carma prompt start [--name <name>] [--base-plugin <id>] [--ui <file|json>]`,
  `prompt message <id> --role user|assistant <content>`,
  `prompt edit <id> [--name] [--ui]`, `prompt list|show <id>|remove <id>`,
  `prompt apply <id> --artifact <path.clap>`; compact JSON outputs.
- Bass takes: `carma project_audio split` creates project-local takes and
  `carma project_audio list` lists all project sources (the legacy
  `carma bass list` alias lists only `bass_take` entries). `send record --bass`
  is not part of this surface; standalone `carma record` remains a plain file
  take.

## Audio split and chop

- `carma project_audio split <input> --bar <n> [-c <project.json>]` writes
  project-local slices, while standalone slicing stays on `carma audio split
  <input> --bar <n> [--bpm <bpm>]` (`--bar` = positive integer bars per slice,
  default 1; legacy project-scope `audio split` remains accepted). `carma
  project_audio list|show|remove|link` manages project-local sources and
  `bass list` remains a legacy alias for bass-take entries. Input/global audio
  is never modified.
- Project scope applies when `-c` is given or `project.json` exists in cwd.
  `<input>` accepts a WAV path or a global audio id; bar boundaries come from
  the project tempo/meter maps with frame 0 = beat 0 (same click-grid
  arithmetic; final partial bar included). Slices write to
  `<project>/media/bass/<date>_take_<index>_bar_x_to_y.wav` (temp+fsync+rename),
  with UTC split date `YYYY-MM-DD`, smallest positive `index` unused by
  existing bass takes for that date, and 1-based inclusive `x`/`y`. Each slice
  is registered in project `sources[]` as `{id, path, sample_rate, channels,
  frames, kind:"bass_take", name:"<date>_take_<index>_bar_x_to_y",
  recording:"<date>_take_<index>", bar_start:x, bar_end:y}`; slice id is the
  deduped name. All sources commit in one project-lock save; failure cleans new
  slice files and leaves input/document untouched. Output is
  `{"sources":[...]}`. `carma project_audio list [-c]` prints all project
  sources and `carma bass list [-c]` remains a legacy alias printing bass-take
  sources in document order.
- Standalone outside a project: `<input>` is a WAV file; grid is 4/4 at 120
  BPM by default with `--bpm <bpm>` override (`--bpm` rejected in project
  scope); slices write beside the input as `<stem>_bar_x_to_y.wav` with
  1-based inclusive bar range and final partial bar included; existing targets
  are refused; output is `{"files":[...]}`.
- Chop: `carma sound chop <audio-id> <name> --start <frame> --end <frame>
  [--id <sound-id>]` reads the 48 kHz global audio, requires
  `0 <= start < end <= frames`, writes the exact frame region as a new
  48 kHz/24-bit WAV under `lib/sounds/` (temp+rename, basename dedup, never in
  place), and registers a new global `sounds[]` entry (`path` inside
  `lib/sounds/`, `gain:1.0`, no `note`) pointing at it. Invalid source or region
  fails naming it and leaves catalogs and media untouched.

## Frontend fixture mapping

| Frontend fixture / UI item | Real surface |
| --- | --- |
| Lib `Audios` items / Rec audio item | global `audios[]` entry + WAV in `lib/audios/`; project timeline use adds `{id, audio}` source ref |
| Lib `sounds` item (name, waveform, optional note) | global `sounds[]` entry + WAV in `lib/sounds/`; `note` optional detected MIDI pitch; waveform derived from WAV |
| Lib `soundbanks` item (name, type, color, keys/pads) | global `soundbanks[]` entry; type filter maps to `drum`/`pad` |
| Soundbank/Rec plugin slots `plugin1`, `plugin2` | global plugin definition + plugin instance entry in `soundbanks[].plugins[]` / `keys[].plugins[]` with `state` |
| Soundbank/Rec AI prompt | global `drafts[]` multi-turn conversation (new or `base_plugin` duplicate/modify); explicit apply produces a global plugin; no asset target |
| CLAP instrument fixture in pad picker | project `instruments[]` entry registered by `carma instrument add`; pad source chooses `channel.instrument` vs `channel.soundbank` |
| Bass takes (`BassTake`: id, label, name, waveform) | project-local `sources[]` entry with `kind:"bass_take"` + WAV in project `media/bass/`; label is UI shorthand, waveform derived |
| `beats`/`pads` patterns, `song` 8-bar sequences, Lib tags/search/preview | arrangement, patterns, tags and preview remain frontend-only; no document fields added here |

## Delivery boundaries

- Library and CLI: global `audios`/`sounds`/`soundbanks` catalogs and commands;
  sounds own WAVs in `lib/sounds/` with optional `note`; project `sources[]`
  library refs `{id, audio}` plus legacy path/bass support; import and
  non-bass take registration write global audios + project refs; validation,
  atomic writes and delete cascades.
- Playback: soundbanks play through the instrument seam from global catalogs;
  Drum per-key sounds; Pad single sound pitched by `key - (note ?? 60)`; pad
  source choice `channel.soundbank` or project `channel.instrument` CLAP;
  staged edits at plan/`reload`; missing assets/instruments fail naming entry;
  deterministic byte-identical render/live tests.
- Audio split and chop: `carma project_audio split/list/show/remove/link`
  project-local sources (legacy `carma audio split` project scope and
  `carma bass list` aliases), standalone `carma audio split` `_bar_x_to_y`
  files, and `carma sound chop` writing a new WAV in `lib/sounds/` + new global
  sound without touching source audio.
- Plugins and drafts: global plugin catalog + duplicate, fixed 240×160 UI
  manifest (continuous knob, selector knob, monitor), plugin instance slots
  with `state:loading|failed|ready|activated` and enable/disable/refresh, host
  effect-session chain application at plan/reload, global multi-turn plugin
  drafts with `base_plugin` and explicit artifact apply; project `instruments[]`
  stays unchanged.
