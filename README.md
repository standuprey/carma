# carma

Modular audio recording software for Linux. A workspace of small, exchangeable
Rust crates behind one CLI: project files, metronome, multi-input recording,
track/clip playback, MIDI tracks with an instrument process, authoring
commands, and a long-lived daemon controlled over a Unix socket.

The first deliverable was a recording CLI for a Focusrite Scarlett Solo. It
grows toward a headless DAW: every module (clock, audio I/O, recorder,
engine, transport) is a crate behind a trait, and the frontend is a thin
client over a JSONL socket protocol (see "Listening to daemon events").
The Tauri + React desktop frontend lives in `frontend/`; the current screens
run over fixed in-memory fixtures and are not wired to the daemon or library
commands yet.

## Why this exists

carma is a personal project first. It exists because I wanted a recorder for
my Focusrite Scarlett Solo that I understand end to end — every line, every
format, every failure mode — instead of a vast application I rent. It is not
competing with Ardour or Reaper on features; it is trying to be *mine*:
small enough to hold in my head, and shaped by how I like to work — from a
terminal, in text, deterministically.

The engineering intent is "divide and conquer". Modularity is the deliberate
differentiation: every module (clock, audio I/O, recorder, engine,
transport, frontend) is an exchangeable crate behind a trait, so no part is
ever locked in. That modularity is the means; what it buys is the
properties that actually distinguish carma — headless operation, a document
as the single source of truth, byte-identical renders, a protocol any
frontend (including an LLM) can drive. `docs/comparison.md` maps that
against Ardour, Audacity, BespokeSynth, Carla, Element, Qtractor and Reaper.

Built for one user first; if it serves others, good.

## Prerequisites

- **Linux.** The project targets Linux only; the CLI uses Unix sockets, and
  the audio backend is PipeWire.
- **Rust toolchain** (edition 2021, workspace on the latest stable). A `mise`
  config pins `rust = "latest"` — `mise install` sets it up if you use mise;
  otherwise any recent stable `cargo` works.
- **PipeWire** with audio pipe/session support (the `libpipewire` dev files,
  e.g. `pipewire` / `libpipewire-devel` on most distros). Required for real
  hardware capture and playback. For a Scarlett: connect it, leave the default
  routing alone, and confirm it appears in `carma devices`.
- **Node and pnpm** for the web frontend and its tests; a Tauri Linux host also
  needs the Tauri system dependencies (WebKitGTK and friends) for
  `tauri:build`.
- **`$XDG_RUNTIME_DIR`** (set on any normal session). The daemon binds its
  control socket under `$XDG_RUNTIME_DIR/carma/<slug>.sock`, falling back to
  `/tmp` when unset.

No PipeWire or hardware is needed to build, run the test suite, or exercise
the CLI headlessly — see [Headless / fake capture](#headless--fake-capture).

## Install

Build from source:

```sh
cargo build --release
```

The binary lands at `target/release/carma`. Install it on your `PATH` either
by copying it or with cargo install:

```sh
cargo install --path crates/cli
```

Run the test suite (works without audio hardware):

```sh
cargo test
```

## Quick start

```sh
# list your input/output devices as JSON (each with a stable key)
carma devices

# bind your hardware to the project's default aliases in the local catalog
carma port bind input in --device "<input key or name>"
carma port bind output out --device "<output key or name>"

# scaffold a project (slug derived from the name: "Good Carma" -> good_carma)
carma create ~/Music "Good Carma"

# record a take inside the project until Ctrl-C
cd ~/Music/good_carma
carma record
```

carma keeps its non-project data under `~/.carma` (`$CARMA_DATA_DIR` moves
the whole root, useful in tests or a custom home): `carma create` with no
folder scaffolds into `~/.carma/projects/<slug>/`, `carma instrument add`
copies each registered library into the shared store
`~/.carma/instruments/` with the project's registry entry pointing at it
absolutely, and machine-local device bindings live in
`~/.carma/devices/ports.json`.

Default capture is the live hardware input bound to the project's first
`ports.inputs` alias (`in` in a fresh project) at 48 kHz / 24-bit stereo,
written to `media/take_<timestamp>.wav`. Enable the metronome first if you
want a click and count-off while recording:

```sh
carma config set metronome.enabled true
carma config set tempo[0].bpm 100
carma record
```

The count-off clicks sound **deeper** than the click you record against (220
Hz by default, an octave below the other-beat click) so the count-in is
unmistakable and the first recorded downbeat is obvious. Tune or replace them
with the optional `metronome.count_off` block (`frequency_hz`, `gain`);
without the block the deeper default is used, so existing projects keep
working.

MIDI notes render through the plugin host. Author tracks, start the daemon
(it spawns the host), and play notes into a take with the raw-key client:

```sh
carma create midi-track                 # empty midi track, wired to the first bus
carma create audio-track --source <id>  # audio track, one playable clip at 0
carma daemon                            # also spawns `carma synth` (the plugin host)
carma synth &                           # re-attach a dead host by hand, if needed
carma vkey                              # raw-key client: octave shift, velocity, gate
carma send record --track <midi-track-id>   # notes-only take; merges one clip at stop
```

An unbound midi track renders through the built-in tone voice (the in-process
double). To sound a real instrument, register a CLAP plugin library first and
point the track at the registry entry (`add` copies the library into the
`~/.carma/instruments/` store and appends a registry entry):

```sh
carma instrument add ~/plug/surge-xt.clap --id surge
carma config set tracks[0].channel.instrument surge
```

## Frontend

`frontend/` is the Tauri + React/TypeScript desktop UI for the beat-pad-bass
sequencer described on the Carma tldraw UX board:
<https://www.tldraw.com/f/qxT-v6K0RG3-cCsm2ZYa8>. The top strip opens
`Rec`, `Lib`, `Settings` and the `Song/Bar` toggle; `Soundbank` opens from a
Lib card:

- **Song**: three sequence lanes (`Beats`, `Pads (= Beats)`, `Bass takes`)
  that start empty with a four-bar `+` control; picking a bar and repeat count
  writes a block such as `A x 16`. The ruler shows 32 bars by default and
  scrolls horizontally as the song grows; Song carries no soundbank selection.
- **Bar**: the beat-making workspace with section libraries, note rows, step
  grids, per-note soundbank pickers, mute/solo, gain and pan controls, and
  optional CLAP-instrument fixtures on pad rows.
- **Lib**: `Audio`, `Sounds` and `Soundbank` tabs with search, AND-ed tags,
  the soundbank `All / Beats / Pads` filter, preview/delete card actions,
  in-memory import cells, and delete confirmation. Audio lists imported/raw
  library audio only, not recorded bass takes.
- **Sound**: separate screen with editable selected sound, assign/unassign,
  pitch detection, plugin generation chat prompt and sound plugin slots. With
  a sound selected, `Edit waveform` opens the wav operations editor for that
  sound (selection + operation buttons + single param form; Apply updates
  waveform/duration, Cancel closes without changes).
- **Soundbank**: separate screen with editable soundbank name and Drum/Pad
  type, key or pad assignments, multi-bank switching and soundbank plugin
  slots. Plugin slots preview fixture plugins with component grids and a
  pencil opening the generating chat on Rec, Sound and Soundbank. Prompt
  drafts keep a generated plugin id, renameable provisional name, stopped
  state and resumable conversation.
- **Rec**: one in-memory audio item with a Capture → Mold → Chop flow, rename,
  duplicate, undo, save audio, simulated capture/import, chop regions saved into
  Lib/sounds, plugin slots and a plugin generation chat. `2 Mold` lets you
  select a waveform region and apply one wav operation (`Normalize`, `Gain`,
  `Fade`, `Trim`, `Reverse`, `Pitch shift` with optional `Preserve duration`,
  `Time stretch`, `Formula`); Apply updates the waveform/duration and pushes
  the pre-apply audio onto Undo, Cancel returns to Capture without changing
  audio, and failures show the indexed error with audio unchanged.
- **Settings** is a placeholder for now.

All of these screens are frontend-only over fixed sample fixtures: there is
no audio output, recording, file import persistence, daemon connection or
real plugin/model call yet. Wav operations go through `frontend/src/platform.ts`
and use a deterministic, side-effect-free browser fallback that updates the
in-memory waveform/duration (no file is written). Bar edits, Rec state and
library changes reset on reload. The Tauri host under `frontend/src-tauri/`
currently adds only hardware MIDI control-surface input (emitting normalized
`midi-control` events); it has no daemon IPC commands.

Run the frontend in a browser with Vite:

```sh
pnpm --dir frontend install
pnpm --dir frontend run dev      # http://localhost:1420
pnpm --dir frontend run typecheck
pnpm --dir frontend run build
pnpm --dir frontend run test
```

The Tauri desktop host sits beside it:

```sh
pnpm --dir frontend run tauri:dev
pnpm --dir frontend run tauri:build
cargo check -p carma-frontend
```

Accepted pure HTML/CSS prototypes are kept under `frontend/prototypes/`:
`shell/`, `design/`, `bar-rows/`, `screens/`, `library/`, `soundbank/` and
`rec/`, each with its own README and screenshots in `screenshots/` (including
the implementation captures for Rec and Soundbank). Open any `index.html`
directly in a browser; these prototypes also have no audio, file or daemon
side effects. The tldraw board above is the authoritative layout reference;
the accepted prototypes record the settled look and feel. Keyboard navigation
and multi-key sequences are documented in [keybindings.md](keybindings.md) and
shown in the app with `?`. See
[docs/tests/13-ux-library.md](docs/tests/13-ux-library.md) for the manual
frontend/library CLI run sheet.

## The CLI

Every command has its own help: `carma help` (or no arguments) lists the
commands, and `carma <command> --help` — including the nested trees `carma
create midi-track`, `carma create audio-track`, `carma config get|set` and
every `carma send <cmd>` — prints that command's own rubrics. `carma help
<command>` is the long form of `--help`.

```
carma devices                     list input/output devices as JSON
carma port list|bind|unbind       manage machine-local device bindings
carma create [<path>] <name>      scaffold a new project (default path:
                                  ~/.carma/projects)
carma create midi-track           append an empty midi track to a project
carma create audio-track          append an audio track to a project
carma record                      record a take inside a project until Ctrl-C
carma metronome                   play the click until Ctrl-C
carma config get|set              read or write a project JSON value
carma history list|restore|undo|redo
                                  inspect or move through project snapshots
carma import <file>...            convert audio files into the global library
                                  and append project source references
carma audio add|split|list|show|remove
                                  manage global audio files; split standalone WAVs
carma project_audio list|show|remove|link|split
                                  manage project-local audio sources and takes
carma sound add|set|chop|list|show|remove
                                  manage global playable sounds
carma soundbank add|set|duplicate|remove|list|show|assign|unassign
                                  manage global soundbanks
carma soundbank plugin add|remove|enable|disable|refresh
                                  manage soundbank effect-plugin chains
carma plugin list|show|remove|duplicate
                                  manage global effect plugins
carma prompt start|message|edit|list|show|remove|apply
                                  manage global multi-turn plugin drafts
carma wav apply <src> <dst> <ops.json>
                                  apply waveform operations to a new WAV
carma render                      render the timeline offline to mixdown + stems
carma instrument add|list         register an external CLAP plugin library into a
                                  project and list the registered instruments
carma daemon                      run the daemon until SIGINT/SIGTERM
carma synth                       run the plugin host (foreground)
carma vkey                        raw-key terminal client: map keys to notes
carma status                      print the daemon's status snapshot
carma send <cmd>                  forward one command to the running daemon
                                  (record|note|play|pause|stop|move|autom|
                                  reload|status)
```

Shared options:

- `-c, --config <file>` — project file to read/write (default: `./project.json`)
- `-p, --port, --input-port <port_alias>` — take capture selector: a
  declared input alias for hardware capture, or a declared output alias to
  capture that sink's monitor (default: first `ports.inputs` alias; the
  explicit `--input-port` name is the spelled-out form on `send record`)
- `-o, --output <out.wav>` — recording destination (default: `<project>/media/take_<timestamp>.wav`)
- `--bpm <bpm>` — metronome tempo override (default: `tempo[0].bpm`)
- `--bars <bars>` — stop the metronome after this many whole bars

### Commands

**`devices`** — prints the device surface as a JSON array, e.g.
`[{"name":"Headphones","key":"alsa:acp:Headphones","direction":"output","kind":"hardware","hardware_channels":[1,2]},
{"name":"system: Headphones (monitor)","key":"alsa_output.Headphones.monitor","monitor_of":"alsa:acp:Headphones","direction":"input","kind":"monitor","hardware_channels":[1,2]}]`.
Every entry carries its stable `key`; monitor entries also carry `monitor_of`
(the sink device's `key`), while hardware entries omit it. Use the keys/names
to bind aliases with `carma port bind`. Read-only: it never creates or changes
the binding catalog.

**`port list|bind|unbind`** — manage the machine-local binding catalog (see
*Device bindings and portable projects* below). `port list` prints the catalog
JSON; `port bind input|output <alias> --device <selector> [--channels 1,2]`
resolves `<selector>` against live hardware devices of that direction (exact
key, node name or description; monitors excluded), defaults channels to all
`hardware_channels`, rejects empty or non-subset channels, overwrites an
existing alias, and errors listing live candidates on no/ambiguous match.
Binding a monitor as an input is refused with a hint to bind its sink as an
output and capture through that alias. `port unbind <alias>` removes the alias
from both direction maps and errors on an unknown alias. All three print the
resulting catalog JSON.

**`create [<path>] <name>`** — scaffolds `<path>/<slug>/project.json` (with an
explicit `<path>`, or `~/.carma/projects` by default) with the default `in`
and `out` port aliases, an empty track surface (`sources`/`tracks`), a Master
bus and the metronome routed to `out`, a 120 bpm / 4-4 default, and
`history.limit` 100. It does not enumerate devices, write the catalog, or add
monitor entries. The project name is slugified: `"Good Carma"` → `good_carma`.
Fails if the target directory already exists and is non-empty. Prints the
created file's path.

**`create midi-track`** — appends an empty `"type":"midi"` track to the
project, wired to the named `--output` bus or the first one. A direct
document write (no daemon); when a daemon is up the append is announced as a
track notify so a running session re-plans.

**`create audio-track`** — the audio twin of `create midi-track`, with an
optional `--source <id>`: with it, the new track carries one playable clip at
`position.audio` 0 whose `length.audio` is the source's full frames in ticks,
so a just-recorded take plays back immediately. Unknown bus / unknown or
frameless source fail fast.

**`record`** — records until Ctrl-C. With the metronome enabled it plays the
click (plus count-off) into the routed output and mixes the loop bed into the
take; the WAV still captures the input only. `-p <alias>` selects a declared
input alias for hardware capture or a declared output alias to capture that
sink's monitor; without `-p` the first `ports.inputs` alias is used. Prints a
live per-beat indicator (`|` downbeat, `.` other beats) and a summary of
written frames on exit. A write failure or full disk mid-take fails the take.
This standalone command writes a plain project media take; a daemon take
stopped after `send record` is registered into the global audio library and
appended as a `{id, audio}` project source reference (or source+clip for an
audio `--track` target), and that write-back failure leaves the take in place
and announces an error without failing stop.

**`metronome`** — plays the click to the project's `metronome.output.port`
alias without recording, until Ctrl-C or `--bars`.

**`config get` / `config set`** — read and write the project JSON by
dot+index path (`tempo[0].bpm`, `meter[0].numerator`,
`metronome.output.port`, `history.limit`). A value that parses as JSON is
stored as-is; any
other text is stored as a string, so plain ids need no quotes (write `"my id"`
for strings with spaces). Malformed paths, unclosed brackets, and absurd
indexes are rejected without touching the file. After a write the CLI notifies
a running daemon so the live-applied keys re-plan an active session at a
render boundary without restarting it: a `tempo`/`meter` edit re-grids the
click line, a `tracks`/`playback.loops` edit re-resolves the running playback
plan (removed clips stop, a loop-region growth is adopted, a gain change is
audible within one quantum, a take's click+clip bed re-plans), and a `buses`
output-route edit drains in-flight quanta to the current sink and swaps the
sink at a quantum boundary — the new port takes over with no audible gap. A
take's capture input stays the one its `send record -p` chose; it is never a
`config set` live target. `playback.start` is acknowledged but only seeds a
future `send play`, and `metronome` keys are acknowledged but not applied
live. No daemon is not an error.

**`history list|restore|undo|redo`** — inspect and move through the project's
snapshot timeline under `<project>/history/` (`project_<UTC timestamp>.json`,
`history.limit` default 100 with `0` keeping all). Every project write archives
the pre-write document, debounced to one snapshot per 5 s burst; `list` prints
timestamps ascending as a JSON array. `restore <ts>`, `undo` and `redo` flush
unarchived live state first, write the target bytes verbatim, and print
`restored <ts>`; new writes clear redo and delete its snapshot branch. An
active daemon session (`count-off`, `recording`, `playing`, `paused`) is
stopped before a swap; a failed or timed-out stop aborts without touching
`project.json`. See `docs/tests/10-project-history.md` for a short manual
walkthrough.

**`import <file>...`** — decodes MP3, OGG/Vorbis, FLAC, AIFF, and WAV at any
supported rate, converts them into the global audio library
(`$CARMA_DATA_DIR/lib/audios/`) as 48 kHz / 24-bit PCM WAV, and appends one
project `sources[]` reference `{id, audio}` per file. Inputs already in
48k/24-bit WAV are copied without re-encoding. Prints one line per import; a
corrupt file fails the whole import and leaves both the library and the
document untouched. Runs in-process, never through the daemon.

**`audio add|split|list|show|remove`** — manage global raw audio files in
`lib/audios/audios.json` with their WAVs beside the catalog. `add <name>
<file> [--id <id>]` converts/copies to 48k/24-bit WAV (preserving the input
basename with `-1`/`-2` dedup), `list`/`show <id>` print compact JSON,
`remove <id>` deletes the entry and its owned WAV. `audio split <input> [--bar
<n>] [--bpm <bpm>] [-c <project.json>]` cuts a 48 kHz WAV into bar-length
slices (default 1 bar, final partial bar included) without modifying the
source: standalone it writes `<stem>_bar_x.wav` (single bar) or
`<stem>_bar_x_to_y.wav` (multi-bar) beside the input using
4/4 at 120 BPM (or `--bpm`), refuses existing targets, and prints
`{"files":[...]}`. Project-scoped splitting lives on
`carma project_audio split`.

**`wav apply <src> <dst> <ops.json>`** — standalone deterministic waveform
editor: a single pass over `<src>` (16/24-bit PCM or 32-bit float, mono/stereo,
any sample rate) writing a new 24-bit PCM WAV at the source rate/channels,
never editing in place. `<ops.json>` is the `{"ops":[...]}` document with
half-open frame regions or prior named-buffer refs, `slice`/`mix`/`replace`
composition, `normalize`/`gain`/`fade`/`trim`/`reverse`, `pitch-shift`,
`time-stretch` and the bounded per-sample `fn` formula op; stdout is compact
JSON `{"dst":...,"frames":...,"sample_rate":...,"channels":...}`. Output is
written atomically (temp beside `dst`, fsync, rename) and validation errors
name `op[i]` (top-level document errors name the ops file) while leaving
existing `dst` untouched. Runs with no daemon, device, project or library;
see [docs/wav-ops.md](docs/wav-ops.md) for the full contract and `fn` grammar
and [docs/tests/14-wav.md](docs/tests/14-wav.md) for the listening sheet.
`carma wav apply` is file-in/file-out and registers nothing: `carma sound chop`
remains the global-audio region→`lib/sounds` wrapper (sharing the same region
slicing and 24-bit write path with `audio split`/`project_audio split`), and
`carma sound add <name> <file>` registers arbitrary edited WAVs as sounds.

**`sound add|set|chop|list|show|remove`** — manage global playable sounds in
`lib/sounds/sounds.json`, each owning a WAV beside the catalog. `add <name>
<file> [--id <id>] [--gain <g>] [--note <0..127>]` converts/copies the media
with basename dedup; `set <id> [--name] [--gain] [--note <0..127>|--clear-note]`
edits metadata; `chop <audio-id> <name> --start <frame> --end <frame> [--id
<sound-id>]` writes the exact frame region of a global 48 kHz audio as a new
48 kHz/24-bit WAV under `lib/sounds/` and registers a new sound without
touching the source audio or its catalog; `remove <id>` deletes the sound and
its owned WAV, prunes key assignments in every global soundbank, and reports
them under `pruned`. `gain` is finite `0.0..=4.0` (default `1.0`); `note` is
an optional native MIDI pitch.

**`project_audio list|show|remove|link|split`** — manage project-local
audio sources in `project.json` (`sources[]`). `list [-c <project.json>]`
prints every source in document order; `show <id>` prints one entry;
`remove <id>` deletes the entry and its owned project-local WAV without
touching the global library; `link <audio-id>` checks the global library and
appends a `{id, audio}` reference with a deduped id; `split <input> [--bar
<n>] [-c <project.json>]` slices a WAV path or global audio id using the
project tempo/meter maps, writes
`media/bass/<date>_take_<index>_bar_x.wav` or `..._bar_x_to_y.wav` and registers `bass_take`
sources (`kind`, `recording`, `bar_start`, `bar_end`) under one project
commit, printing `{"sources":[...]}`.

**`soundbank add|set|duplicate|remove|list|show|assign|unassign`** — manage
global soundbanks in `lib/soundbanks/soundbanks.json`. `add <name> --type
drum|pad [--id] [--color <token>]`, `set <id> [--name] [--type] [--color]`,
`duplicate <id> [--name <name>] [--new-id <id>]`, `remove|show|list`,
`assign <bank> <key> <sound> [--gain <g>]` and `unassign <bank> <key>`.
Keys are 0..127 and stay sorted; Drum banks allow distinct sounds per key,
Pad banks require one sound across their keys; colors are lowercase tokens.
Catalog writes are locked and atomic; validation errors name the catalog
entry and leave the file unchanged.

**`soundbank plugin add|remove|enable|disable|refresh`** — manage the ordered
CLAP effect-plugin chain on a whole soundbank (both Drum and Pad banks use the
same bank-wide chain). Each instance entry stores `{slot, plugin, state}`;
states are `activated` (processing), `ready` (validated/bypassed), `loading`
(artifact missing) or `failed` (invalid artifact/parameters). `add <bank>
--plugin <plugin-id> [--slot] [--bypass]` picks the lowest free `plugin<n>`
slot when omitted; `enable`/`disable` toggle `ready`/`activated`; `refresh`
re-validates artifacts. `loading`/`failed` slots fail the next plan/reload
naming bank/slot; edits apply at the next plan or reload.

**`plugin list|show|remove|duplicate`** — manage global effect plugins in
`lib/plugins/plugins.json` with `.clap` artifacts beside it. Definitions
carry a fixed 240x160 UI manifest (`continuous` knob, `selector` knob,
`monitor` controls on an 8 px grid) validated against the artifact at add,
apply and plan time. `duplicate <id> [--name] [--new-id]` copies definition
and artifact with `derived_from` set to the source; `remove <id>` refuses
while a soundbank slot or draft `base_plugin` references it and names the
references.

**`prompt start|message|edit|list|show|remove|apply`** — manage global
multi-turn plugin drafts in `lib/plugins/drafts.json`. `start [--name]
[--base-plugin <id>] [--ui <file|json>]` creates a `discussing` draft (empty
240x160 UI by default); `message <id> --role user|assistant <content>`
appends ordered messages; `edit <id> [--name] [--ui]`, `list`, `show`,
`remove`; `apply <id> --artifact <path.clap>` validates draft name/UI and the
effect artifact/parameters, copies the artifact into `lib/plugins/` deduped,
creates a reusable plugin (`derived_from` = `base_plugin` when set), and marks
the draft `applied`. Invalid drafts/artifacts change nothing and stay
`discussing`; drafts never compile plugins or mutate chains/assets.

All library/plugin/draft commands print compact JSON and require no project
file unless noted. The shared library root is `$CARMA_DATA_DIR/lib/` (default
`~/.carma/lib/`): `audios/audios.json`, `sounds/sounds.json`,
`soundbanks/soundbanks.json`, `plugins/plugins.json` and
`plugins/drafts.json`, with media/artifacts beside them. Missing catalogs
read empty; each write uses a sidecar lock and temp+fsync+rename; IDs default
to slugified names with `-1`/`-2` dedup. The frontend screens remain
fixture-only and do not call these commands yet; pitch detection,
time-stretch DSP, plugin compilation and LLM drafting are out of scope, and
there is no `send record --bass` (bass takes are created by `project_audio split`).

**`render`** — renders the timeline offline without a daemon, device, or socket: one mixdown named
after the project folder plus one pre-bus stem per track with clips into `--output-dir` (default
`<project>/render/`), deterministic names and overwrites. `--format wav|ogg|mp3` (default wav,
48 kHz 24-bit) applies to every file; `--from`, `--to`, and `--bars` select the range (default:
from `playback.start` or 0 to the natural content end, including instrument tails). MIDI tracks
render through the instrument seam with registered CLAP instruments; the metronome click never
enters render output; reruns are byte-identical per format.

**`instrument add` / `instrument list`** — register an existing CLAP plugin
library into the project: `add <library.clap> [--id <id>] [--plugin <id>]`
copies the library into the shared store `~/.carma/instruments/`, prints
the plugin ids the library exposes, and appends an `instruments[]` entry
(`id` from `--id` or the file stem, `format` clap, the absolute store path;
`--plugin` pins the descriptor to load — without it the library's first
descriptor is used). An id that is already registered, or a `--plugin` id
the library does not
expose, is refused with nothing written. `list` prints the registered
entries. Both are direct document writes, no daemon, like `import`.

**`daemon`** — the long-lived engine process. Binds a JSONL control socket at
`$XDG_RUNTIME_DIR/carma/<slug>.sock` and serves requests until SIGINT/SIGTERM.
Fails fast on a corrupt project file or when another daemon already holds the
project's socket. Prints the socket path on start.

**`status`** — prints the daemon's status snapshot (transport position, active
take/playback) as compact JSON. Fails fast if no daemon is running.

**`synth`** — the plugin host: binds the midi socket transport (the daemon's
listener) and answers render windows — frame-stamped note data in, rendered
stereo audio out. Stateless windows render through the same builtin tone
voice as the in-process double; session windows render registered CLAP
instruments from the project's `instruments[]` registry. A registry entry's
`plugin` names the descriptor inside the `.clap` library to load, a missing
`plugin` loads the library's first descriptor, and a `plugin` the library
does not expose refuses the session instead of loading a different voice.
The daemon spawns it at start (override the command with `CARMA_HOST`), and
a hand run re-attaches a dead host.

**`vkey`** — a raw-key terminal client for the note input path: maps computer
keys to notes (octave shift keys, velocity, gate = key hold) and sends
`note on/off` only while a midi take records, echoing every press on its own
screen. On a terminal that reports key press/repeat/release, a release
closes the note and auto-repeat never toggles it; a dumb terminal keeps the
fallback where re-pressing a held key closes it. A frontend speaking the
protocol — the engine stays UI-free.

**`send <cmd>`** — thin client forwarding one command to the daemon:
`record` (start a take; `--input-port <alias>` chooses the capture alias like
`-p`/`--port` — an input alias for hardware capture or an output alias for
its sink's monitor — and `--track <id>` records onto a track — a midi target
starts the notes-only take (no input port, no WAV) whose pushed notes merge
into that track at stop, an audio target records the normal audio take and
appends its WAV as a clip on that track at the take-start position; an
unknown track id, or a port alongside a midi target, is refused before
anything starts), `note <on|off> <pitch> [<velocity>]` (push one note into
the running notes-only take), `autom <target> <value>` (one live automation
point, e.g. `send autom tracks.trk-1.gain 0.7`, applied to the running
playback session at the next quantum boundary — takes never capture
automation, so it is refused while a take records), `play` (play the
project's clips to their resolved output; `--arm-automation` marks the pass
as the one capture path that merges the performed automation into
`project.json` when it stops — without it the moves are auditioned and
discarded at stop), `pause` (freeze the running playback session; a later
`play` resumes from the frozen position), `move <pos>` (set the transport
position — idle: the next play starts there; playing: the live session
jumps there), `stop` (end the current take or playback), `status`, and
`reload` (force a full re-read of `project.json` after manual edits). All
fail fast without a daemon.

**`completions <zsh|bash|fish>`** — prints the shell completion script for the
named shell (default from `$SHELL`): commands, subcommands (`create`, `send`,
`config`, `history`, `completions`, `port`) and per-command options. Static
scripts — regenerate (or re-`carmab` and re-source) after command changes.
Dynamic values (track/source names and port aliases) are not completed.

### Device bindings and portable projects

Device identity lives outside `project.json` in a machine-local catalog at
`~/.carma/devices/ports.json` (under the data root, so `$CARMA_DATA_DIR` moves
it with the rest of `~/.carma`). It is a JSON object with two alias maps:

```json
{
  "inputs": {
    "in": {"device_key": "fake-input-1", "device": "Fake Input 1", "channels": [2]}
  },
  "outputs": {
    "out": {"device_key": "fake-speakers", "device": "Fake Speakers", "channels": [1, 2]}
  }
}
```

- `device_key` is the live device's stable `key` from `carma devices` (its
  `object.path`, else node name); `device` is a display description recorded at
  bind time for humans only, never used for matching.
- `channels` is a non-empty 1-based integer subset of the device's
  `hardware_channels`.
- Only hardware inputs and outputs are bindable. Monitors are derived from
  their sink (`monitor_of`), never catalog entries.
- A missing file reads as an empty catalog; malformed JSON or an invalid
  binding is an error and is never overwritten.
- The catalog is written only by `carma port bind|unbind`: updates are
  serialized with a sidecar lock and replaced atomically. `carma devices`, the
  daemon, hotplug and `create` never write it; discovery stays live at plan
  time.

```sh
carma port list
carma port bind input in --device "Scarlett Solo USB" --channels 1
carma port bind output out --device <stable-key>
carma port unbind in
```

`carma port bind` writes the resolved `device_key` into the catalog and prints
the resulting JSON. On no match or multiple matches it errors listing the live
hardware candidates (key + description) of that direction. Binding a monitor
as an input is refused with a hint to bind its sink as an output alias and
capture through it. Binding changes take effect at the next plan/session (a
fresh `record`, `play` or daemon session); a running session keeps its route
and a take keeps its chosen capture input.

Project documents reference logical aliases only: `ports.inputs` and
`ports.outputs` hold `{alias}` entries such as `[{"alias":"in"}]` and
`[{"alias":"out"}]`, and bus/metronome routes hold alias strings. `create`
writes one input alias `in` and one output alias `out`, routes the Master bus
and metronome to `out`, and never enumerates devices.

Device-opening plans (`record`, `metronome`, `play`) resolve only the aliases
they reference: the declared alias is looked up in the catalog, then matched
against live hardware of that direction by exact `device_key`. A missing
alias, missing/stale `device_key`, missing live device or unavailable channel
subset is a hard error naming the alias, its route and the live hardware
candidates (key + description); there is no name fallback or implicit
single-device substitution. Unused aliases do not fail an unrelated plan, and
offline `render` stays device-free and never reads the catalog.

### Recording system audio (monitor capture)

Every output sink PipeWire exposes also has a **monitor** capture port. It
appears in `carma devices` as a separate kind: named `system: <sink>
(monitor)`, direction `input`, `kind: "monitor"`, carrying `monitor_of` set to
its sink's stable `key`. Monitors are not project ports and cannot be bound in
the catalog; bind the sink as an output alias and capture through that alias
instead. The take records whatever plays out of that sink — browser, desktop
audio, other apps:

```sh
# bind the sink as an output alias (once)
carma port bind output out --device "Scarlett Solo USB"

# -p <output alias> captures that sink's live monitor
carma record -p out -o external.wav
```

Or on a running daemon: `carma send record --input-port out` (or `-p out`).
The output alias resolves through the catalog `device_key` to the live sink,
then to the live monitor whose `monitor_of` matches that sink's key — never by
parsing the display name. A missing sink or sink without a live monitor errors
naming the output alias, and an alias present in both input and output
directions is an ambiguity error.

A monitor hears **everything routed to that sink** — that is the point, and
it includes carma's own output when it shares the sink. Two consequences:

- A take whose click (metronome, count-off) and any clip playback route to
  the monitored sink mixes them into the WAV alongside the external audio.
  That is documented behavior, not a bug: the sink monitor captures the sink.
- For a clean recording of external audio only, keep carma's sound **off**
  the monitored sink: route the project's outputs (buses, the metronome
  output) to a different sink alias — e.g. the interface's other output pair —
  or run a clipless take (`metronome.enabled: false`) whose click is routed to
  another alias, and the monitor WAV holds only the external audio.

There is **no monitoring return path**: the capture never feeds back into an
output. The performer hears the recording device directly (your interface's
zero-latency pass-through), not through the app — a capture routed to an
output would be an open feedback loop, so the app never builds one.

A short manual check lives in
[docs/tests/12-portable-ports.md](docs/tests/12-portable-ports.md); earlier
monitor-only checks are in
[docs/tests/11-system-capture.md](docs/tests/11-system-capture.md).

### Listening to daemon events

The daemon broadcasts live events over the same Unix socket, JSONL (one JSON
object per line), for any client that opts in. The CLI does not expose this —
it is for raw socket clients (TUI, scripts, web frontends).

1. Start the daemon for the project:

   ```sh
   cd ~/Music/good_carma
   carma daemon
   ```

2. Connect to the control socket and send a `subscribe` request:

   ```sh
   # socket path: $XDG_RUNTIME_DIR/carma/<slug>.sock
   socat - UNIX-CONNECT:"${XDG_RUNTIME_DIR:-/tmp}/carma/good_carma.sock"
   ```

   The request is one JSONL line. Wire version `v` must match (currently `1`);
   `id` may be any string — responses echo it, events do not:

   ```json
   {"v":1,"type":"request","id":"abc","cmd":"subscribe","events":["state","position"]}
   ```

   The daemon answers `ok` echoing the accepted event list, then streams
events until the connection closes. A connection with an empty filter
receives nothing; an empty or unknown event list is refused.

Events (each its own JSONL line):

- `{"v":1,"type":"state","state":"idle"}` / `"count-off"` / `"recording"` /
  `"playing"` / `"paused"` — episode transitions, broadcast on `record`,
  `play`, `pause` and `stop`: a recording take reports `count-off` during
  its pre-roll and `recording` only once capture starts; `pause` freezes a
  playback session at `paused`.
- `{"v":1,"type":"position","frames":1234}` — transport position in
  session frames (count-off included), throttled ~20 Hz while a session runs.
- `{"v":1,"type":"config","key":"tempo[0].bpm","effect":"eligible"}` —
  a live-document notify outcome: `eligible` means the daemon accepted the
  key for live application, `staged` means written-and-acknowledged only.
  A `stop` that registered a take source, appended a record-into-track clip,
  merged a notes take, or merged an armed pass's captured automation also
  stages one `config` event per written key (`sources[i]`, `tracks[i].clips[n]`,
  or `automation.tracks.<id>.gain|pan` / `automation.buses.<id>.<param>`).
- `{"v":1,"type":"reload"}` — the daemon re-read `project.json`.
- `{"v":1,"type":"hotplug"}` — declared, no emitter yet.
- `{"v":1,"type":"error","error":"..."}` — async failures (e.g. disk
  full mid-take) and a take that finalized but could not write back to
  `project.json` (its take source was not saved, or an armed pass's automation
  curves were not), emitted before the subsequent `idle` transition.

A minimal client, line-oriented like the daemon expects:

```python
#!/usr/bin/env python3
# listen to carma events for the given project; run `carma daemon` first
import json, os, socket, sys

slug = sys.argv[1] if len(sys.argv) > 1 else os.path.basename(os.getcwd())
base = os.environ.get("XDG_RUNTIME_DIR", "/tmp")
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(f"{base}/carma/{slug}.sock")
req = {"v": 1, "type": "request", "id": "py", "cmd": "subscribe",
       "events": ["state", "position", "error"]}
sock.sendall((json.dumps(req) + "\n").encode())

while True:
    line = sock.makefile().readline()
    if not line:
        break
    msg = json.loads(line)
    if msg["type"] not in ("ok",):  # skip our subscribe ack
        print(line.rstrip())
```

Requests (`status`, `record`, `play`, `stop`, `config`, `reload`) work on the
same connection, answered on the same stream — responses and events never
interleave. Requests carry an `id` that the matching response echoes, so a
client can pair them; events are unpaired broadcasts.

### Headless / fake capture

Audio code paths can run without PipeWire or hardware for testing and for
CI-able scenarios:

```sh
CARMA_DEVICES=fake    # the device snapshot is the built-in fake surface
CARMA_CAPTURE=fake    # every source/sink is a built-in fake that stands in
```

Both accept only the exact value `fake`; anything else fails fast. The fake
device surface exposes two hardware inputs, two hardware outputs, and a
`fake-monitor` input linked with `monitor_of: "fake-speakers"`, which makes
`carma port` and output-alias monitor capture testable without PipeWire. This
is how the CLI's project scenarios (record, metronome, import, play) are
tested.

## Project file

`project.json` is the source of truth — user intent, not runtime state. A
scaffolded file contains:

- `sample_rate` (48000), and the audio-tick grid
  (`ticks_per_second` 282240000, `subdivisions_per_quarter_note` 960)
- `ports.inputs` / `ports.outputs` declaring logical aliases (`[{"alias":"in"}]`,
  `[{"alias":"out"}]`); device bindings live in the local catalog above
- `tempo[]` / `meter[]` maps (e.g. `[{"at":{"beats":0},"bpm":120.0}]`)
- `metronome` block (`enabled`, `count_off_bars`, click tones, optional
  `count_off` tone, `output.port`)
- track surface: `sources`, `tracks`, `buses` (a Master bus routed to `out`),
  `playback` (start position and `loops[]`), `instruments`
  (registered CLAP plugin libraries — see `carma instrument add`) and
  `automation` (gain/pan curves per track and bus, written by
  `send autom` / an armed playback pass)

Tracks come in two kinds: `"audio"` tracks hold sample-locked audio clips
(`position`/`length` in audio ticks), `"midi"` tracks hold note clips
(pitch, velocity, gate) positioned in fractional beats on the click-grid
machinery, so a tempo/meter change relocates them with the grid. A midi
track's `channel.instrument` references a project `instruments[]` id and
`channel.soundbank` references a global `soundbanks[]` id; they are mutually
exclusive, and with neither the track renders through the built-in tone
voice. `sources[]` entries are either a global `{id, audio}` reference or a
project-local path (legacy audio or `kind: "bass_take"` slices); sounds,
soundbanks, plugins and prompt drafts live only in `~/.carma/lib/`, never in
`project.json`.

Transport state (position, active take, trips) lives in daemon memory, never
in the file. `config set` and the authoring commands are the persistence
paths; the one sanctioned session write-back is `stop`, which registers
finalized non-bass audio takes into the global audio library and appends
`{id, audio}` refs to `sources[]` (for a `--track` audio take it appends the
take's source and clip on that track in the same critical section), merges
a notes-only take's episode into its midi track as one clip, and merges an
armed playback pass's captured automation episode into `automation` (takes
themselves never capture automation). A take without `--track` never places
a clip; takes outside the project `media/` folder are not registered.
Frontends read the live state from the daemon's event stream (see
"Listening to daemon events") and from `status` snapshots.

## Architecture

```
crates/
  interfaces  traits and shared types (Engine, Clock, AudioSource, SAMPLE_RATE)
  clock       sample-accurate timeline clock
  config      project.json load/save, dot+index get/set, create scaffolding
  audio-io    PipeWire capture sources behind the AudioSource trait (+ fake)
  metronome   tempo/meter-map-driven click line
  recorder    WAV capture (48 kHz / 24-bit)
  engine      facade: plan, route, run a take or playback session
  playback    clip rendering, seamless loop regions
  config::library  global audios/sounds/soundbanks/plugins/drafts catalogs
  import      media decoding -> lib/audios WAVs, bar split and sound chop
  instrument  register external CLAP libraries -> ~/.carma/instruments/ -> instruments[]
  synth       plugin host: midi socket transport, tone voice, CLAP effects and
              Drum/Pad soundbank rendering
  wav         WAV/RIFF read/write, shared 24-bit writer and deterministic
              waveform ops (`carma wav apply`; region writes used by split/chop)
  protocol    JSONL envelope, request/response types
  daemon      long-lived engine process + control socket
  cli         the `carma` front end (this README's commands)
```

The CLI never reaches into clock, audio-io or recorder directly — it drives
the engine facade and the config file, which keeps any frontend (TUI, web,
scripts) able to talk to a running daemon over the socket.

## Status

Active development toward a headless DAW. The CLI, global sound/soundbank
library, soundbank playback, bar-split bass takes, chop-to-sounds, standalone
wav editor (`carma wav apply`), plugin chains/prompt drafts and the
fixture-backed Tauri/React UX are in place; the frontend is not yet connected
to the backend. See `docs/direction.md` for the
roadmap, `docs/history.md` for closed epics, and the manual run sheets in
`docs/tests/` for the hardware verification procedures.
