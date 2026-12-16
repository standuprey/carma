# carma

Modular audio recording software for Linux. A workspace of small, exchangeable
Rust crates behind one CLI: project files, metronome, multi-input recording,
track/clip playback, and a long-lived daemon controlled over a Unix socket.

The first deliverable is a recording CLI for a Focusrite Scarlett Solo. It is
designed to grow toward a headless DAW: every module (clock, audio I/O,
recorder, engine, transport) is a crate behind a trait, and the frontend is a
thin client over a JSONL socket protocol.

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
# list your input/output devices as JSON
carma devices

# scaffold a project (slug derived from the name: "Good Carma" -> good_carma)
carma create ~/Music "Good Carma"

# record a take inside the project until Ctrl-C
cd ~/Music/good_carma
carma record
```

Default capture is the project's first input port at 48 kHz / 24-bit stereo,
written to `media/take_<timestamp>.wav`. Enable the metronome first if you
want a click and count-off while recording:

```sh
carma config set metronome.enabled true
carma config set tempo[0].bpm 100
carma record
```

## The CLI

Run `carma help` (or no arguments) for the full usage text.

```
carma devices                               list input/output devices as JSON
carma create <path> <name>                  scaffold a new project
carma record [-p <input_port_id>] [-o <out.wav>] [-c <project.json>]
                                            record a take inside a project until Ctrl-C
carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]
                                            play the click until Ctrl-C
carma config get [--config <file>] [<path>]    read a project JSON value
carma config set <path> <value> [--config <file>]  write a value
carma import <file>... [-c <project.json>]  convert audio files into media/
carma daemon [-c <project.json>]            run the daemon until SIGINT/SIGTERM
carma status [-c <project.json>]            print the daemon's status snapshot
carma send record [-p <input_port_id>] [-c <project.json>]
carma send play [-c <project.json>]
carma send stop [-c <project.json>]
carma send status [-c <project.json>]
carma send reload [-c <project.json>]
```

Shared options:

- `-c, --config <file>` — project file to read/write (default: `./project.json`)
- `-p, --port <input_port_id>` — input port to capture from (default: first `ports.inputs`)
- `-o, --output <out.wav>` — recording destination (default: `<project>/media/take_<timestamp>.wav`)
- `--bpm <bpm>` — metronome tempo override (default: `tempo[0].bpm`)
- `--bars <bars>` — stop the metronome after this many whole bars

### Commands

**`devices`** — prints the device surface as a JSON array, e.g.
`[{"name":"Headphones","direction":"output","hardware_channels":[1,2]}]`. Use it
to find the input port id you pass to `record -p`.

**`create <path> <name>`** — scaffolds `<path>/<slug>/project.json` with
populated `ports`, an empty track surface (`sources`/`tracks`), a Master bus
and the metronome routed to the first output, and a 120 bpm / 4-4 default. The
project name is slugified: `"Good Carma"` → `good_carma`. Fails if the target
directory already exists and is non-empty. Prints the created file's path.

**`record`** — records until Ctrl-C. With the metronome enabled it plays the
click (plus count-off) into the routed output and mixes the loop bed into the
take; the WAV still captures the input only. Prints a live per-beat indicator
(`|` downbeat, `.` other beats) and a summary of written frames on exit. A
write failure or full disk mid-take fails the take.

**`metronome`** — plays the click to the project's `metronome.output.port`
without recording, until Ctrl-C or `--bars`.

**`config get` / `config set`** — read and write the project JSON by
dot+index path (`tempo[0].bpm`, `meter[0].numerator`,
`metronome.output.port`). A value that parses as JSON is stored as-is; any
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

**`import <file>...`** — decodes MP3, OGG/Vorbis, FLAC, AIFF, and WAV at any
supported rate, converts them to 48 kHz / 24-bit PCM WAV under `media/`, and
registers one `sources[]` entry per file. Inputs already in 48k/24-bit WAV are
copied without re-encoding. Prints one line per import; a corrupt file fails
the whole import and leaves the document untouched. Runs in-process, never
through the daemon.

**`daemon`** — the long-lived engine process. Binds a JSONL control socket at
`$XDG_RUNTIME_DIR/carma/<slug>.sock` and serves requests until SIGINT/SIGTERM.
Fails fast on a corrupt project file or when another daemon already holds the
project's socket. Prints the socket path on start.

**`status`** — prints the daemon's status snapshot (transport position, active
take/playback) as compact JSON. Fails fast if no daemon is running.

**`send <cmd>`** — thin client forwarding one command to the daemon:
`record` (start a take, optionally `-p <port>` to choose the capture port),
`autom <target> <value>` (one live automation point, e.g.
`send autom tracks.trk-1.gain 0.7`, applied to the running playback session
at the next quantum boundary — takes never capture automation, so it is
refused while a take records), `play` (play the project's clips to
their resolved output; `--arm-automation` marks the pass as the one capture
path that merges the performed automation into `project.json` when it stops
— without it the moves are auditioned and discarded at stop), `pause`,
`move <pos>`, 
`stop` (end the current take or playback), `status`, and `reload` (force a
full re-read of `project.json` after manual edits). All fail fast without a
daemon.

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

- `{"v":1,"type":"state","state":"idle"}` / `"playing"` / `"recording"` —
  episode transitions, broadcast on `record`, `play` and `stop`.
- `{"v":1,"type":"position","frames":1234}` — transport position in
  session frames (count-off included), throttled ~20 Hz while a session runs.
- `{"v":1,"type":"config","key":"tempo[0].bpm","effect":"eligible"}` —
  a live-document notify outcome: `eligible` means the daemon accepted the
  key for live application, `staged` means written-and-acknowledged only.
  A `stop` that appended a take source or merged an armed pass's captured
  automation also stages one `config` event per written key (`sources[i]`, or
  `automation.tracks.<id>.gain|pan` / `automation.buses.<id>.<param>`).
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

Both accept only the exact value `fake`; anything else fails fast. This is
how the CLI's project scenarios (record, metronome, import, play) are tested.

## Project file

`project.json` is the source of truth — user intent, not runtime state. A
scaffolded file contains:

- `sample_rate` (48000), and the audio-tick grid
  (`ticks_per_second` 282240000, `subdivisions_per_quarter_note` 960)
- `ports.inputs` / `ports.outputs` with generated ids
- `tempo[]` / `meter[]` maps (e.g. `[{"at":{"beats":0},"bpm":120.0}]`)
- `metronome` block (`enabled`, `count_off_bars`, click tones, `output.port`)
- track surface: `sources`, `tracks`, `buses` (a Master bus routed to the
  first output), `playback` (start position and `loops[]`)

Transport state (position, active take, trips) lives in daemon memory, never
in the file. `config set` is the single persistence path; the one sanctioned
session write-back is `stop`, which appends finalized takes to `sources[]`
and merges an armed playback pass's captured automation episode into
`automation` (takes themselves never capture automation). Frontends read
the live state from the daemon's event stream (see "Listening to daemon
events") and from `status` snapshots.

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
  import      media decoding -> media/ WAVs -> sources[]
  wav         standalone WAV framing used by recorder/playback
  protocol    JSONL envelope, request/response types
  daemon      long-lived engine process + control socket
  cli         the `carma` front end (this README's commands)
```

The CLI never reaches into clock, audio-io or recorder directly — it drives
the engine facade and the config file, which keeps any frontend (TUI, web,
scripts) able to talk to a running daemon over the socket.

## Status

Active development toward a headless DAW. See `docs/directions.md` for the
roadmap, `docs/history.md` for closed epics, and `docs/features/<slug>/` for
per-epic specs and verification (including the Scarlett run sheets in
`docs/tests/`).
