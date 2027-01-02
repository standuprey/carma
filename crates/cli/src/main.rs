//! `carma` command-line front end. Parses `devices`, `create`, `config` and
//! `record` (which runs inside a project), drives the engine facade and prints
//! the result. It never reaches into clock, audio-io or recorder directly.

use std::path::PathBuf;
use std::process::ExitCode;

use engine::CarmaEngine;
use interfaces::{Engine, SAMPLE_RATE};

mod libcli;
mod plugincli;
mod vkey;
mod wavcli;

/// Top-level help: the command index. Every command routes `--help`/`-h` to its
/// own dedicated rubrics below; a usage error points at the right one instead of
/// dumping this whole page. `carma help [<cmd> [<sub>]]` also resolves to it via
/// [`help_for`].
const USAGE: &str = "\
carma — modular audio recorder

USAGE:
    carma <command> [options]

COMMANDS:
    devices                     list input/output devices as JSON
    port list|bind|unbind       manage machine-local device bindings
    create [<path>] <name>      scaffold a new project (default path:
                                ~/.carma/projects)
    create midi-track           append an empty midi track to a project
    create audio-track          append an audio track to a project
    record                      record a take inside a project until Ctrl-C
    metronome                   play the click until Ctrl-C
    render                      render the timeline non-realtime to files
    config get|set              read or write a project JSON value
    history list|restore|undo|redo
                                inspect or move through project snapshots
    import <file>...            convert audio files into the global library and
                                append project source references
    audio add|set|split|list|show|remove
                                manage global audio files and split by bars
    project_audio list|show|remove|link|split
                                manage project-local audio sources
    sound add|set|chop|list|show|remove
                                manage global playable sounds
    soundbank add|set|duplicate|remove|list|show|assign|unassign
                                manage global soundbanks
    soundbank plugin add|remove|enable|disable|refresh
                                manage soundbank effect-plugin chains
    plugin list|show|remove|duplicate
                                manage global effect plugins
    prompt start|message|edit|list|show|remove|apply
                                manage global multi-turn plugin drafts
    wav apply <src> <dst> <ops.json>
                                apply waveform operations to a new WAV
    instrument add|list         register an external CLAP library into a project
                                and list the registered instruments
    daemon                      run the daemon until SIGINT/SIGTERM
    synth                       run the plugin host (foreground)
    vkey                        raw-key terminal client: map keys to notes
    status                      print the daemon's status snapshot
    send <cmd>                  forward one command to the running daemon
                                (record|note|play|pause|stop|move|autom|reload|status)
    completions <shell>         print shell completion scripts (zsh|bash|fish)

OPTIONS:
    -h, --help              print this page; `carma <command> --help` (or
                            `carma help <command>`) prints that command's own
                            rubrics. The nested trees carry their own pages:
                            `create midi-track`, `create audio-track`,
                            `config get`, `config set` and every `send <cmd>`.
";

const DEVICES_HELP: &str = "\
carma devices — list input/output devices as JSON

USAGE:
    carma devices

Lists every hardware input/output and system monitor port the engine sees as
one JSON array, e.g.
[{\"name\":\"Headphones\",\"key\":\"alsa:acp:Headphones\",\"direction\":\"output\",\"kind\":\"hardware\",\"hardware_channels\":[1,2]},
{\"name\":\"system: Headphones (monitor)\",\"key\":\"alsa_output.Headphones.monitor\",\"monitor_of\":\"alsa:acp:Headphones\",\"direction\":\"input\",\"kind\":\"monitor\",\"hardware_channels\":[1,2]}].
Every entry carries its stable `key`; monitor entries carry `monitor_of`, the
sink device's key. Read-only: never creates or changes the binding catalog.

No options.
";

const PORT_HELP: &str = "\
carma port — manage the machine-local device binding catalog

USAGE:
    carma port list
    carma port bind input|output <alias> --device <selector> [--channels 1,2]
    carma port unbind <alias>

Bindings live in ~/.carma/devices/ports.json ($CARMA_DATA_DIR overrides the
data root) as {inputs, outputs} maps from alias to
{device_key, device, channels}. Every command prints the resulting catalog
JSON. Run `carma port <subcommand> --help` for details.
";

const PORT_LIST_HELP: &str = "\
carma port list — print the device binding catalog

USAGE:
    carma port list

Prints the catalog JSON. A missing catalog file prints
{\"inputs\":{},\"outputs\":{}} without creating it.

No options.
";

const PORT_BIND_HELP: &str = "\
carma port bind — bind a device to a port alias

USAGE:
    carma port bind input|output <alias> --device <selector> [--channels 1,2]

Resolves <selector> against live hardware devices of that direction by exact
key, node name or description (monitors are excluded). Channels default to
the device's full hardware channel set; --channels takes a comma-separated
1-based subset. Overwrites an existing alias and prints the catalog JSON.
Binding a monitor as input is refused: bind its sink as an output alias and
capture with -p <output alias>.

OPTIONS:
    --device <selector>    device key, node name or description
    --channels <list>      comma-separated 1-based channels (default: all)
    -h, --help             print this help
";

const PORT_UNBIND_HELP: &str = "\
carma port unbind — remove a port alias binding

USAGE:
    carma port unbind <alias>

Removes <alias> from the catalog and prints the resulting catalog JSON.
Errors when the alias is unknown.

OPTIONS:
    -h, --help    print this help
";

const CREATE_HELP: &str = "\
carma create [<path>] <name> — scaffold a new project

USAGE:
    carma create [<path>] <name>

Scaffolds <path>/<slug>/project.json and prints the created file's path.
<path> defaults to ~/.carma/projects (the whole data root moves with
$CARMA_DATA_DIR); an explicit path still scaffolds exactly there. The
project declares default `in`/`out` port aliases without enumerating devices.
Track authoring lives under the same command (see below for each):
    carma create midi-track [-c <project.json>] [--output <bus_id>]
    carma create audio-track [--source <source_id>] [--output <bus_id>] [-c <project.json>]

Run `carma create midi-track --help` or `carma create audio-track --help`.
";

const CREATE_MIDI_TRACK_HELP: &str = "\
carma create midi-track — append an empty midi track to a project

USAGE:
    carma create midi-track [-c <project.json>] [--output <bus_id>]

Appends an \"type\":\"midi\" track wired to the named bus, or the document's
first one, and prints the new track's id. A direct document write: no daemon
required; a running daemon picks the append up by re-planning. No daemon is
not an error.

OPTIONS:
    -o, --output <bus_id>   bus to wire the track to (default: first bus)
    -c, --config <file>     project file to read/write (default: project.json)
    -h, --help              print this help
";

const CREATE_AUDIO_TRACK_HELP: &str = "\
carma create audio-track — append an audio track to a project

USAGE:
    carma create audio-track [--source <source_id>] [--output <bus_id>] [-c <project.json>]

Appends an \"type\":\"audio\" track wired to the named bus, or the document's
first one, and prints the new track's id. A direct document write: no daemon
required; a running daemon picks the append up by re-planning. With --source
the track is scaffolded with one playable clip at audio-tick position 0
referencing the source, so a just-recorded take plays back immediately.

OPTIONS:
    --source <source_id>    scaffold one clip referencing this source
    -o, --output <bus_id>   bus to wire the track to (default: first bus)
    -c, --config <file>     project file to read/write (default: project.json)
    -h, --help              print this help
";

const RECORD_HELP: &str = "\
carma record — record a take inside a project until Ctrl-C

USAGE:
    carma record [-p <port_alias>] [-o <out.wav>] [-c <project.json>]

OPTIONS:
    -p, --port, --input-port <port_alias>
                               input alias for hardware capture, or output alias
                               to capture that sink's monitor (default: first
                               ports.inputs); resolved through the device catalog
    -o, --output, --out <out.wav>
                               output file (default: <project>/media/take_<timestamp>.wav)
    -c, --config <file>        project file (default: project.json)
    -h, --help                 print this help
";

const METRONOME_HELP: &str = "\
carma metronome — play the click to the routed output until Ctrl-C

USAGE:
    carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]

OPTIONS:
    --bpm <bpm>         tempo override (default: tempo[0].bpm)
    --bars <bars>       stop after this many whole bars (default: until Ctrl-C)
    -c, --config <file> project file (default: project.json)
    -h, --help          print this help
";

const IMPORT_HELP: &str = "\
carma import <file>... — convert audio files into the global library and project

USAGE:
    carma import <file>... [-c <project.json>]

Converts each input audio file — a WAV at any supported coding/rate, or a
compressed format (mp3, ogg/vorbis, flac, aiff) — into the global audio
library as a 48 kHz / 24-bit PCM WAV and appends one {id, audio} sources[]
reference per file. An input that already is a 48k/24-bit WAV is copied
without re-encoding. A corrupt or undecodable input fails the whole import
and leaves both the library and the document untouched.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const RENDER_HELP: &str = "\
carma render — render the timeline non-realtime to files

USAGE:
    carma render [--from <bar.beat[.subdiv]|frame>] [--to <bar.beat[.subdiv]|frame>]
                 [--bars <bars>] [--format wav|ogg|mp3] [--output-dir <dir>] [-c <project.json>]

Renders the project's playback timeline non-realtime — no daemon, no device,
no socket — to a mixdown named after the project folder plus one pre-bus
stem per track with clips (by track name), into --output-dir (default
<project>/render/), and exits. The format applies to the mixdown and every
stem: wav is 48 kHz / 24-bit PCM, ogg and mp3 use fixed encoder defaults (no
knobs). Existing files are overwritten; the metronome click never enters
any output. Reruns are byte-identical per format, and the wav mixdown
byte-equals the fake-sink live playback path for the same range. The render
is deterministic per frame from (document, clock): MIDI tracks render
through the instrument seam (the tone double today), audio clips and
automation as planned.

RANGE:
    --from <pos>     start: bar.beat[.subdiv] or a frame (default:
                     playback.start.audio, else 0)
    --to <pos>       explicit end (exclusive): bar.beat[.subdiv] or a frame
    --bars <bars>    end: this many whole bars from --from's bar
    (with neither, the range ends at the natural content end — the max over
     audio clip ends and midi clip beat-ends via the grid; a forever loop in
     the range without an explicit end errors, an empty range errors, a
     clipless project with an explicit range renders silence)

OPTIONS:
    --format <fmt>      output format: wav (default), ogg or mp3
    --output-dir <dir>  output folder (default: <project>/render/)
    -c, --config <file> project file (default: project.json)
    -h, --help          print this help
";

const INSTRUMENT_HELP: &str = "\
carma instrument — register external CLAP instruments in a project

USAGE:
    carma instrument add <library.clap> [--id <id>] [--plugin <id>] [-c <project.json>]
    carma instrument list [-c <project.json>]

`add` copies the library into the shared store (~/.carma/instruments/,
$CARMA_DATA_DIR overrides the root), prints the plugin ids the library
exposes, and appends an `instruments[]` entry (id from `--id` or the file
stem; `format` clap; the absolute store path; `plugin` when `--plugin`
pinned the descriptor to load, else the first descriptor). An id already
registered or a `--plugin` the library does not expose is refused. `list`
prints the registered entries. These commands are direct project writes —
no daemon needed.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const INSTRUMENT_ADD_HELP: &str = "\
carma instrument add <library.clap> [--id <id>] [--plugin <id>] [-c <project.json>]

Copies the library into the shared store (~/.carma/instruments/, with
$CARMA_DATA_DIR overriding the data root), prints the plugin ids it
exposes, and appends an `instruments[]` entry: `id` from `--id` (default:
the file stem), `format` clap, the absolute store `path`, and `plugin` when
`--plugin` pinned the descriptor to load (absent = the library's first
descriptor). An id already registered or a `--plugin` the library does not
expose is refused and nothing is changed.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const INSTRUMENT_LIST_HELP: &str = "\
carma instrument list [-c <project.json>]

Prints one line per registered `instruments[]` entry: id, format, path and
(where set) the pinned plugin descriptor, tab-separated.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const DAEMON_HELP: &str = "\
carma daemon — run the daemon until SIGINT/SIGTERM

USAGE:
    carma daemon [-c <project.json>]

Binds the control socket and serves JSONL requests until interrupted. Fails
fast on a bad project file and on a second daemon already holding the
project's socket. Prints the socket path on start.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SYNTH_HELP: &str = "\
carma synth — run the plugin host (foreground)

USAGE:
    carma synth [-c <project.json>]

Binds the midi socket transport and renders notes to audio: the builtin tone
voice over the stateless window protocol, and loaded CLAP instruments from
the project's instruments[] registry over the session protocol. The daemon
spawns it at start (override the command with CARMA_HOST); running it by hand
re-attaches a dead host. Ctrl-C stops it; `&` backgrounds it.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const VKEY_HELP: &str = "\
carma vkey — raw-key terminal client: map keys to notes

USAGE:
    carma vkey [-c <project.json>]

Maps computer keys to notes (octave shift, velocity, gate = key hold), echoes
every mapped press, and sends note on/off only while a midi take records.
Runs until Esc or Ctrl-C. The daemon must be running.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const STATUS_HELP: &str = "\
carma status — print the daemon's status snapshot

USAGE:
    carma status [-c <project.json>]

Prints the daemon's status snapshot (the `status` request's result) as
compact JSON. Fails fast without a daemon.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_HELP: &str = "\
carma send <cmd> — forward one command to the running daemon

USAGE:
    carma send record [--input-port <port_alias>] [--track <track_id>] [-c <project.json>]
    carma send note <on|off> <pitch> [<velocity>] [-c <project.json>]
    carma send play [--arm-automation] [-c <project.json>]
    carma send pause [-c <project.json>]
    carma send stop [-c <project.json>]
    carma send move <pos> [-c <project.json>]
    carma send autom <target> <value> [-c <project.json>]
    carma send reload [-c <project.json>]
    carma send status [-c <project.json>]

Run `carma send <cmd> --help` for a subcommand's own rubrics.
";

const SEND_RECORD_HELP: &str = "\
carma send record — start a take on the daemon

USAGE:
    carma send record [--input-port <port_alias>] [--track <track_id>] [-c <project.json>]

Starts a take on the daemon and prints the response's result. --track on a
midi track starts a notes-only take (no input port, no WAV) whose pushed
notes merge into that track at stop; --track on an audio track records the
normal audio take and appends its WAV as a clip on that track at the
take-start position.

OPTIONS:
    -p, --port, --input-port <port_alias>
                               input alias for hardware capture, or output alias
                               to capture that sink's monitor (default: first
                               ports.inputs); resolved through the device catalog
    --track <track_id>         record into this track (midi: notes-only take;
                               audio: audio take appended as a clip)
    -c, --config <file>        project file (default: project.json)
    -h, --help                 print this help
";

const SEND_NOTE_HELP: &str = "\
carma send note — push one note into the running notes-only take

USAGE:
    carma send note <on|off> <pitch> [<velocity>] [-c <project.json>]

`on` requires a velocity 0-127 (the note's velocity); `off` closes the
pending note on the pitch — its gate is echoed. Refused while idle, playing
or recording an audio take.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_PLAY_HELP: &str = "\
carma send play — play the project's clips until stop

USAGE:
    carma send play [--arm-automation] [-c <project.json>]

Plays the project's clips to their resolved output until stop (resumes a
paused playback session). --arm-automation merges performed automation into
the document when the session stops.

OPTIONS:
    --arm-automation    capture `send autom` moves during the pass
    -c, --config <file> project file (default: project.json)
    -h, --help          print this help
";

const SEND_PAUSE_HELP: &str = "\
carma send pause — pause the running playback session

USAGE:
    carma send pause [-c <project.json>]

Freezes the running playback session; `send play` resumes it.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_STOP_HELP: &str = "\
carma send stop — end the current take or playback session

USAGE:
    carma send stop [-c <project.json>]

Ends whatever is active: the recording take or the playback session.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_MOVE_HELP: &str = "\
carma send move — set the transport position

USAGE:
    carma send move <pos> [-c <project.json>]

Sets the transport position. Idle: the next play starts there. Playing: jumps
the live session there. <pos> is an absolute frame or bar.beat[.subdiv].

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_AUTOM_HELP: &str = "\
carma send autom — feed a live automation value to a playback session

USAGE:
    carma send autom <target> <value> [-c <project.json>]

Feeds a live value for target (tracks|buses.<id>.<gain|pan>) into the running
playback session, applied live at the next quantum. Discarded unless the play
was armed; refused while a take is recording.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SEND_RELOAD_HELP: &str = "\
carma send reload — force the daemon to re-read project.json

USAGE:
    carma send reload [-c <project.json>]

Tells the running daemon to re-read the project document fully — the manual
fallback for hand-edited files.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const CONFIG_HELP: &str = "\
carma config — read or write project JSON values

USAGE:
    carma config get [--config <file>] [<path>]
    carma config set <path> <value> [--config <file>]

SUBCOMMANDS:
    get [<path>]      print the value at the dot+index path (or the whole document)
    set <path> <value>  write <value> at path, persisting the change

Run `carma config get --help` or `carma config set --help` for the details.
";

const CONFIG_GET_HELP: &str = "\
carma config get — read a project JSON value

USAGE:
    carma config get [--config <file>] [<path>]

Prints the value at the dot+index path, or the whole document when no path is
given. Errors when the file is absent or the path does not exist.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const CONFIG_SET_HELP: &str = "\
carma config set — write a project JSON value

USAGE:
    carma config set <path> <value> [--config <file>]

Writes <value> at the dot+index path, persisting the change. The value is
parsed as JSON when it parses; otherwise the raw text is written as a string.
When a daemon runs, the CLI also sends a best-effort notify so it re-plans.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const HISTORY_HELP: &str = "\
carma history — inspect or move through project snapshots

USAGE:
    carma history list [--config <file>]
    carma history restore <timestamp> [--config <file>]
    carma history undo [--config <file>]
    carma history redo [--config <file>]

Snapshots live under <project>/history/ with filesystem-safe UTC timestamps
(YYYY-MM-DDTHH-MM-SS). `restore`, `undo` and `redo` flush any unarchived live
state first and stop an active daemon session before swapping `project.json`.

Run `carma history <subcommand> --help` for the details.
";

const HISTORY_LIST_HELP: &str = "\
carma history list — print snapshot timestamps as a JSON array

USAGE:
    carma history list [--config <file>]

Prints snapshot timestamps in ascending order as a JSON array (`[]` when the
project has no history). No daemon is required.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const HISTORY_RESTORE_HELP: &str = "\
carma history restore — swap the project to a snapshot

USAGE:
    carma history restore <timestamp> [--config <file>]

Flushes the unarchived live project to a snapshot, then writes the chosen
snapshot byte-for-byte and prints `restored <timestamp>`. The pre-restore
state becomes the single undo target; redo is cleared and its snapshot files
are deleted. An active daemon session is stopped before the swap; a failed or
timed-out stop aborts without touching project.json.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const HISTORY_UNDO_HELP: &str = "\
carma history undo — move one snapshot back

USAGE:
    carma history undo [--config <file>]

Flushes the live project, writes the previous snapshot byte-for-byte, pushes
the flushed state onto redo and prints `restored <timestamp>`. Fails when
nothing is left to undo. Stops an active daemon session first.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const HISTORY_REDO_HELP: &str = "\
carma history redo — move one snapshot forward

USAGE:
    carma history redo [--config <file>]

Flushes the live project, writes the next undone snapshot byte-for-byte,
pushes the flushed state onto undo and prints `restored <timestamp>`. Fails
when nothing is left to redo. Stops an active daemon session first.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

/// Resolves `carma help [<cmd> [<sub>]]` to a help page, mirroring the parse
/// tree of the `--help`/`-h` dispatch inside every command.
fn help_for(parts: &[&str]) -> Option<&'static str> {
    match parts {
        [] => Some(USAGE),
        ["devices"] => Some(DEVICES_HELP),
        ["port"] => Some(PORT_HELP),
        ["port", "list"] => Some(PORT_LIST_HELP),
        ["port", "bind"] => Some(PORT_BIND_HELP),
        ["port", "unbind"] => Some(PORT_UNBIND_HELP),
        ["create"] => Some(CREATE_HELP),
        ["create", "midi-track"] => Some(CREATE_MIDI_TRACK_HELP),
        ["create", "audio-track"] => Some(CREATE_AUDIO_TRACK_HELP),
        ["record"] => Some(RECORD_HELP),
        ["metronome"] => Some(METRONOME_HELP),
        ["render"] => Some(RENDER_HELP),
        ["config"] => Some(CONFIG_HELP),
        ["config", "get"] => Some(CONFIG_GET_HELP),
        ["config", "set"] => Some(CONFIG_SET_HELP),
        ["history"] => Some(HISTORY_HELP),
        ["history", "list"] => Some(HISTORY_LIST_HELP),
        ["history", "restore"] => Some(HISTORY_RESTORE_HELP),
        ["history", "undo"] => Some(HISTORY_UNDO_HELP),
        ["history", "redo"] => Some(HISTORY_REDO_HELP),
        ["import"] => Some(IMPORT_HELP),
        ["audio"] => libcli::help_page("audio"),
        ["audio", "split"] => libcli::help_page("audio_split"),
        ["project_audio"] => libcli::help_page("project_audio"),
        ["project_audio", "list"] => libcli::help_page("project_audio_list"),
        ["project_audio", "show"] => libcli::help_page("project_audio_show"),
        ["project_audio", "remove"] => libcli::help_page("project_audio_remove"),
        ["project_audio", "link"] => libcli::help_page("project_audio_link"),
        ["project_audio", "split"] => libcli::help_page("project_audio_split"),
        ["sound"] => libcli::help_page("sound"),
        ["sound", "chop"] => libcli::help_page("sound_chop"),
        ["soundbank"] => libcli::help_page("soundbank"),
        ["plugin"] => plugincli::help_page("plugin"),
        ["prompt"] => plugincli::help_page("prompt"),
        ["soundbank", "plugin"] => plugincli::help_page("soundbank_plugin"),
        ["wav"] => wavcli::help_page("wav"),
        ["wav", "apply"] => wavcli::help_page("wav_apply"),
        ["instrument"] => Some(INSTRUMENT_HELP),
        ["instrument", "add"] => Some(INSTRUMENT_ADD_HELP),
        ["instrument", "list"] => Some(INSTRUMENT_LIST_HELP),
        ["daemon"] => Some(DAEMON_HELP),
        ["synth"] => Some(SYNTH_HELP),
        ["vkey"] => Some(VKEY_HELP),
        ["status"] => Some(STATUS_HELP),
        ["completions"] => Some(COMPLETIONS_HELP),
        ["send"] => Some(SEND_HELP),
        ["send", "record"] => Some(SEND_RECORD_HELP),
        ["send", "note"] => Some(SEND_NOTE_HELP),
        ["send", "play"] => Some(SEND_PLAY_HELP),
        ["send", "pause"] => Some(SEND_PAUSE_HELP),
        ["send", "stop"] => Some(SEND_STOP_HELP),
        ["send", "move"] => Some(SEND_MOVE_HELP),
        ["send", "autom"] => Some(SEND_AUTOM_HELP),
        ["send", "reload"] => Some(SEND_RELOAD_HELP),
        ["send", "status"] => Some(STATUS_HELP),
        _ => None,
    }
}

/// `carma help [<cmd> [<sub>]]`: prints the top-level page, or a command's own
/// rubrics — identical output to that command's `--help`.
fn help(args: impl Iterator<Item = String>) -> ExitCode {
    let parts: Vec<String> = args.collect();
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    match help_for(&refs) {
        Some(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        None => {
            let topic = if refs.is_empty() {
                "<none>".to_string()
            } else {
                refs.join(" ")
            };
            eprintln!("unknown help topic: {topic}\n\ntry 'carma --help' for the command list");
            ExitCode::from(2)
        }
    }
}

const COMPLETIONS_HELP: &str = "\
carma completions — print shell completion scripts

USAGE:
    carma completions <zsh|bash|fish>

Prints the completion script for the named shell on stdout (zsh is the
default when the argument is omitted and $SHELL says zsh). Completes
commands, subcommands (create, send, config, history, completions, port) and
per-command options; it does not complete dynamic values (track/source/port
ids). Regenerate after command changes: the scripts are static.
";

/// The zsh completion script: `#compdef` header, the command list with
/// descriptions, subcommand trees and per-command options. Keep in sync with
/// the dispatch below (a test pins every command name into each script).
const COMPLETIONS_ZSH: &str = r##"#compdef carma
# Generated by `carma completions zsh`; regenerate after command changes.

_carma() {
  local -a cmds opts
  local cmd="${words[2]}"

  if (( CURRENT == 2 )); then
    cmds=(
      'devices:list input/output devices as JSON'
      'port:manage machine-local device bindings'
      'create:scaffold a new project or a track'
      'record:record a take until Ctrl-C'
      'metronome:play the metronome click'
      'config:read or write project JSON values'
      'history:inspect or move through project snapshots'
      'import:register media files as sources'
      'audio:manage global audio files and split by bars'
      'project_audio:manage project-local audio sources'
      'sound:manage global playable sounds'
      'soundbank:manage global soundbanks'
      'plugin:manage global effect plugins'
      'prompt:manage global multi-turn plugin drafts'
      'wav:apply waveform operations to a WAV'
      'render:render the timeline non-realtime to files'
      'instrument:register CLAP instrument libraries'
      'daemon:run the daemon until SIGINT/SIGTERM'
      'synth:run the plugin host (normally spawned by the daemon)'
      'vkey:virtual midi keyboard'
      'status:print the daemon status snapshot'
      'send:forward one command to the running daemon'
      'help:print command help'
      'completions:print shell completion scripts'
    )
    _describe 'command' cmds
    return
  fi

  case "$cmd" in
    create)
      if (( CURRENT == 3 )); then _values 'subcommand' midi-track audio-track; return; fi
      case "${words[3]}" in
        midi-track) opts=(--output -c --config) ;;
        audio-track) opts=(--source --output -c --config) ;;
      esac ;;
    send)
      if (( CURRENT == 3 )); then
        _values 'subcommand' record note play pause stop move autom reload status
        return
      fi
      opts=(-c --config) ;;
    config)
      if (( CURRENT == 3 )); then _values 'subcommand' get set; return; fi
      opts=(-c --config) ;;
    history)
      if (( CURRENT == 3 )); then _values 'subcommand' list restore undo redo; return; fi
      opts=(-c --config) ;;
    port)
      if (( CURRENT == 3 )); then _values 'subcommand' list bind unbind; return; fi
      case "${words[3]}" in
        bind) opts=(--device --channels) ;;
        *) opts=() ;;
      esac ;;
    completions)
      if (( CURRENT == 3 )); then _values 'shell' zsh bash fish; return; fi ;;
    audio)
      if (( CURRENT == 3 )); then _values 'subcommand' add set split list show remove; return; fi
      case "${words[3]}" in
        split) opts=(--bar --bpm -c --config) ;;
        set) opts=(--name --file) ;;
        *) opts=(--id) ;;
      esac ;;
    sound)
      if (( CURRENT == 3 )); then _values 'subcommand' add set chop list show remove; return; fi
      case "${words[3]}" in
        chop) opts=(--start --end --id) ;;
        *) opts=(--id --gain --note --name --clear-note --file) ;;
      esac ;;
    soundbank)
      if (( CURRENT == 3 )); then _values 'subcommand' add set duplicate remove list show assign unassign plugin; return; fi
      case "${words[3]}" in
        add) opts=(--type --id --color) ;;
        set) opts=(--name --type --color) ;;
        duplicate) opts=(--name --new-id) ;;
        assign) opts=(--gain) ;;
        plugin)
          if (( CURRENT == 4 )); then _values 'subcommand' add remove enable disable refresh; return; fi
          case "${words[4]}" in
            add) opts=(--plugin --key --slot --bypass) ;;
            remove|enable|disable|refresh) opts=(--key) ;;
          esac ;;
        *) opts=() ;;
      esac ;;
    plugin)
      if (( CURRENT == 3 )); then _values 'subcommand' list show remove duplicate; return; fi
      opts=(--name --new-id) ;;
    prompt)
      if (( CURRENT == 3 )); then _values 'subcommand' start message edit list show remove apply; return; fi
      opts=(--name --base-plugin --ui --role --artifact) ;;
    project_audio)
      if (( CURRENT == 3 )); then _values 'subcommand' list show remove link split; return; fi
      case "${words[3]}" in
        split) opts=(--bar -c --config) ;;
        *) opts=(-c --config) ;;
      esac ;;
    wav)
      if (( CURRENT == 3 )); then _values 'subcommand' apply; return; fi ;;
    record)
      opts=(-p --port --input-port -o --output --out -c --config) ;;
    metronome)
      opts=(--bpm --bars -c --config) ;;
    render)
      opts=(--from --to --bars --format --output-dir -c --config) ;;
    *)
      opts=(-c --config) ;;
  esac

  (( ${#opts} )) && compadd -a opts
}
(( $+functions[compdef] )) || autoload -Uz compdef
compdef _carma carma
"##;

/// The bash completion script, same surface as the zsh one.
const COMPLETIONS_BASH: &str = r##"# Generated by `carma completions bash`; regenerate after command changes.

_carma() {
  local cur prev cmd opts
  cur="${COMP_WORDS[COMP_CWORD]}"
  prev="${COMP_WORDS[COMP_CWORD-1]}"
  cmd="${COMP_WORDS[1]}"

  if (( COMP_CWORD == 1 )); then
    COMPREPLY=( $(compgen -W 'devices port create record metronome config history import audio project_audio sound soundbank plugin prompt wav render instrument daemon synth vkey status send help completions' -- "$cur") )
    return
  fi

  case "$cmd" in
    create)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'midi-track audio-track' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        midi-track) opts='--output -c --config' ;;
        audio-track) opts='--source --output -c --config' ;;
      esac ;;
    send)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'record note play pause stop move autom reload status' -- "$cur") )
        return
      fi
      opts='-c --config' ;;
    config)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'get set' -- "$cur") )
        return
      fi
      opts='-c --config' ;;
    history)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'list restore undo redo' -- "$cur") )
        return
      fi
      opts='-c --config' ;;
    port)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'list bind unbind' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        bind) opts='--device --channels' ;;
        *) opts='' ;;
      esac ;;
    completions)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'zsh bash fish' -- "$cur") )
        return
      fi ;;
    audio)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'add set split list show remove' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        split) opts='--bar --bpm' ;;
        set) opts='--name --file' ;;
        *) opts='--id' ;;
      esac ;;
    sound)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'add set chop list show remove' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        chop) opts='--start --end --id' ;;
        *) opts='--id --gain --note --name --clear-note --file' ;;
      esac ;;
    soundbank)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'add set duplicate remove list show assign unassign plugin' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        add) opts='--type --id --color' ;;
        set) opts='--name --type --color' ;;
        duplicate) opts='--name --new-id' ;;
        assign) opts='--gain' ;;
        plugin)
          if (( COMP_CWORD == 3 )); then
            COMPREPLY=( $(compgen -W 'add remove enable disable refresh' -- "$cur") )
            return
          fi
          case "${COMP_WORDS[3]}" in
            add) opts='--plugin --key --slot --bypass' ;;
            *) opts='--key' ;;
          esac ;;
        *) opts='' ;;
      esac ;;
    plugin)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'list show remove duplicate' -- "$cur") )
        return
      fi
      opts='--name --new-id' ;;
    prompt)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'start message edit list show remove apply' -- "$cur") )
        return
      fi
      opts='--name --base-plugin --ui --role --artifact' ;;
    project_audio)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'list show remove link split' -- "$cur") )
        return
      fi
      case "${COMP_WORDS[2]}" in
        split) opts='--bar -c --config' ;;
        *) opts='-c --config' ;;
      esac ;;
    wav)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'apply' -- "$cur") )
        return
      fi ;;
    plugin)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'list show remove duplicate' -- "$cur") )
        return
      fi
      opts='--name --new-id' ;;
    prompt)
      if (( COMP_CWORD == 2 )); then
        COMPREPLY=( $(compgen -W 'start message edit list show remove apply' -- "$cur") )
        return
      fi
      opts='--name --base-plugin --ui --role --artifact' ;;
    record) opts='-p --port --input-port -o --output --out -c --config' ;;
    metronome) opts='--bpm --bars -c --config' ;;
    render) opts='--from --to --bars --format --output-dir -c --config' ;;
    *) opts='-c --config' ;;
  esac
  [[ -n "$opts" ]] && COMPREPLY=( $(compgen -W "$opts" -- "$cur") )
}
complete -F _carma carma
"##;

/// The fish completion script, same surface as the zsh one.
const COMPLETIONS_FISH: &str = r##"# Generated by `carma completions fish`; regenerate after command changes.

complete -c carma -f

# Top-level commands.
complete -c carma -n '__fish_use_subcommand' -a 'devices' -d 'list hardware and monitor ports'
complete -c carma -n '__fish_use_subcommand' -a 'port' -d 'manage machine-local device bindings'
complete -c carma -n '__fish_use_subcommand' -a 'create' -d 'scaffold a new project or a track'
complete -c carma -n '__fish_use_subcommand' -a 'record' -d 'record a take until Ctrl-C'
complete -c carma -n '__fish_use_subcommand' -a 'metronome' -d 'play the metronome click'
complete -c carma -n '__fish_use_subcommand' -a 'config' -d 'read or write project JSON values'
complete -c carma -n '__fish_use_subcommand' -a 'history' -d 'project snapshot timeline'
complete -c carma -n '__fish_use_subcommand' -a 'import' -d 'register media files as sources'
complete -c carma -n '__fish_use_subcommand' -a 'audio' -d 'manage global audio files and split by bars'
complete -c carma -n '__fish_use_subcommand' -a 'project_audio' -d 'manage project-local audio sources'
complete -c carma -n '__fish_use_subcommand' -a 'sound' -d 'manage global playable sounds'
complete -c carma -n '__fish_use_subcommand' -a 'soundbank' -d 'manage global soundbanks'
complete -c carma -n '__fish_use_subcommand' -a 'plugin' -d 'manage global effect plugins'
complete -c carma -n '__fish_use_subcommand' -a 'prompt' -d 'manage global multi-turn plugin drafts'
complete -c carma -n '__fish_use_subcommand' -a 'wav' -d 'apply waveform operations to a WAV'
complete -c carma -n '__fish_use_subcommand' -a 'render' -d 'render the timeline non-realtime to files'
complete -c carma -n '__fish_use_subcommand' -a 'instrument' -d 'register CLAP instrument libraries'
complete -c carma -n '__fish_use_subcommand' -a 'daemon' -d 'run the daemon'
complete -c carma -n '__fish_use_subcommand' -a 'synth' -d 'run the plugin host'
complete -c carma -n '__fish_use_subcommand' -a 'vkey' -d 'virtual midi keyboard'
complete -c carma -n '__fish_use_subcommand' -a 'status' -d 'print the daemon status snapshot'
complete -c carma -n '__fish_use_subcommand' -a 'send' -d 'forward one command to the daemon'
complete -c carma -n '__fish_use_subcommand' -a 'help' -d 'print command help'
complete -c carma -n '__fish_use_subcommand' -a 'completions' -d 'print shell completion scripts'

# Subcommands.
complete -c carma -n '__fish_seen_subcommand_from create; and not __fish_seen_subcommand_from midi-track audio-track' -a 'midi-track' -d 'append an empty midi track'
complete -c carma -n '__fish_seen_subcommand_from create; and not __fish_seen_subcommand_from midi-track audio-track' -a 'audio-track' -d 'append an audio track'
complete -c carma -n '__fish_seen_subcommand_from send; and test (count (commandline -opc)) -le 2' -a 'record note play pause stop move autom reload status'
complete -c carma -n '__fish_seen_subcommand_from config; and test (count (commandline -opc)) -le 2' -a 'get set'
complete -c carma -n '__fish_seen_subcommand_from history; and test (count (commandline -opc)) -le 2' -a 'list restore undo redo'
complete -c carma -n '__fish_seen_subcommand_from port; and test (count (commandline -opc)) -le 2' -a 'list bind unbind'
complete -c carma -n '__fish_seen_subcommand_from completions; and test (count (commandline -opc)) -le 2' -a 'zsh bash fish'
complete -c carma -n '__fish_seen_subcommand_from audio; and test (count (commandline -opc)) -le 2' -a 'add set split list show remove'
complete -c carma -n '__fish_seen_subcommand_from project_audio; and test (count (commandline -opc)) -le 2' -a 'list show remove link split'
complete -c carma -n '__fish_seen_subcommand_from sound; and test (count (commandline -opc)) -le 2' -a 'add set chop list show remove'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and test (count (commandline -opc)) -le 2' -a 'add set duplicate remove list show assign unassign plugin'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from plugin; and test (count (commandline -opc)) -le 3' -a 'add remove enable disable refresh'
complete -c carma -n '__fish_seen_subcommand_from plugin; and test (count (commandline -opc)) -le 2' -a 'list show remove duplicate'
complete -c carma -n '__fish_seen_subcommand_from prompt; and test (count (commandline -opc)) -le 2' -a 'start message edit list show remove apply'
complete -c carma -n '__fish_seen_subcommand_from wav; and test (count (commandline -opc)) -le 2' -a 'apply'

# Per-command options.
complete -c carma -n '__fish_seen_subcommand_from record' -s p -l port -l input-port -d 'input alias or output alias for its monitor'
complete -c carma -n '__fish_seen_subcommand_from record' -s o -l output -l out -r -d 'output wav'
complete -c carma -n '__fish_seen_subcommand_from record; or __fish_seen_subcommand_from metronome; or __fish_seen_subcommand_from render; or __fish_seen_subcommand_from config; or __fish_seen_subcommand_from history; or __fish_seen_subcommand_from send; or __fish_seen_subcommand_from import; or __fish_seen_subcommand_from audio; or __fish_seen_subcommand_from project_audio' -s c -l config -rF -d 'project file'
complete -c carma -n '__fish_seen_subcommand_from audio; and __fish_seen_subcommand_from split' -l bar -r -d 'bars per slice'
complete -c carma -n '__fish_seen_subcommand_from project_audio; and __fish_seen_subcommand_from split' -l bar -r -d 'bars per slice'
complete -c carma -n '__fish_seen_subcommand_from audio; and __fish_seen_subcommand_from split' -l bpm -r -d 'standalone tempo override'
complete -c carma -n '__fish_seen_subcommand_from audio; and __fish_seen_subcommand_from set' -l name -r -d 'audio name'
complete -c carma -n '__fish_seen_subcommand_from audio; and __fish_seen_subcommand_from set' -l file -r -d 'replacement wav'
complete -c carma -n '__fish_seen_subcommand_from sound; and __fish_seen_subcommand_from set' -l file -r -d 'replacement wav'
complete -c carma -n '__fish_seen_subcommand_from sound; and __fish_seen_subcommand_from chop' -l start -r -d 'first frame'
complete -c carma -n '__fish_seen_subcommand_from sound; and __fish_seen_subcommand_from chop' -l end -r -d 'frame after region'
complete -c carma -n '__fish_seen_subcommand_from sound; and __fish_seen_subcommand_from chop' -l id -r -d 'explicit sound id'
complete -c carma -n '__fish_seen_subcommand_from metronome' -l bpm -r -d 'tempo override'
complete -c carma -n '__fish_seen_subcommand_from metronome' -l bars -r -d 'stop after this many bars'
complete -c carma -n '__fish_seen_subcommand_from render' -l from -r -d 'start position'
complete -c carma -n '__fish_seen_subcommand_from render' -l to -r -d 'end position'
complete -c carma -n '__fish_seen_subcommand_from render' -l bars -r -d 'bars from --from'
complete -c carma -n '__fish_seen_subcommand_from render' -l format -r -a 'wav ogg mp3' -d 'output format'
complete -c carma -n '__fish_seen_subcommand_from render' -l output-dir -r -d 'output folder'
complete -c carma -n '__fish_seen_subcommand_from create; and __fish_seen_subcommand_from audio-track' -l source -r -d 'source id'
complete -c carma -n '__fish_seen_subcommand_from create; and __fish_seen_subcommand_from midi-track audio-track' -l output -r -d 'bus id'
complete -c carma -n '__fish_seen_subcommand_from port; and __fish_seen_subcommand_from bind' -l device -r -d 'device key, name or description'
complete -c carma -n '__fish_seen_subcommand_from port; and __fish_seen_subcommand_from bind' -l channels -r -d 'comma-separated 1-based channels'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from add' -l type -r -a 'drum pad' -d 'soundbank type'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from add set' -l color -r -d 'palette color token'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from assign' -l gain -r -d 'key gain 0..4'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from plugin; and __fish_seen_subcommand_from add' -l plugin -r -d 'global plugin id'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from plugin' -l slot -r -d 'chain slot name'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from plugin' -l key -r -d 'MIDI key 0..127'
complete -c carma -n '__fish_seen_subcommand_from soundbank; and __fish_seen_subcommand_from plugin; and __fish_seen_subcommand_from add' -l bypass -d 'add the slot ready/bypassed'
complete -c carma -n '__fish_seen_subcommand_from prompt; and __fish_seen_subcommand_from start edit' -l ui -r -d 'UI manifest file or JSON'
complete -c carma -n '__fish_seen_subcommand_from prompt; and __fish_seen_subcommand_from message' -l role -r -a 'user assistant' -d 'message role'
complete -c carma -n '__fish_seen_subcommand_from prompt; and __fish_seen_subcommand_from apply' -l artifact -r -d '.clap artifact path'
complete -c carma -n '__fish_seen_subcommand_from plugin; and __fish_seen_subcommand_from duplicate' -l new-id -r -d 'new plugin id'
"##;

/// `carma completions [<zsh|bash|fish>]`: prints the completion script for the
/// named shell (default: zsh when $SHELL says zsh, else an error listing the
/// supported shells). Static scripts; regenerate after command changes.
fn completions(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma completions --help' for usage";
    let shell = match args.next() {
        Some(s) => s,
        None => match std::env::var("SHELL") {
            Ok(s) if s.ends_with("zsh") => "zsh".to_string(),
            Ok(s) if s.ends_with("bash") => "bash".to_string(),
            Ok(s) if s.ends_with("fish") => "fish".to_string(),
            _ => {
                eprintln!("missing shell for completions (zsh, bash or fish){HINT}");
                return ExitCode::from(2);
            }
        },
    };
    match shell.as_str() {
        "zsh" => println!("{COMPLETIONS_ZSH}"),
        "bash" => println!("{COMPLETIONS_BASH}"),
        "fish" => println!("{COMPLETIONS_FISH}"),
        other => {
            eprintln!("unknown shell: {other} (supported: zsh, bash, fish){HINT}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

/// One decision point for the test capture surface: `CARMA_CAPTURE=fake` swaps
/// every device for the built-in fake source and sink so the CLI's project
/// scenarios run headless without hardware or a PipeWire daemon. Never the
/// default; a bad value fails fast. Shared by every command that records or
/// plays, so the env is read here alone.
fn capture_fake() -> Result<bool, ExitCode> {
    match std::env::var("CARMA_CAPTURE") {
        Ok(v) if v == "fake" => Ok(true),
        Ok(other) => {
            eprintln!("unknown CARMA_CAPTURE value: {other}");
            Err(ExitCode::from(2))
        }
        Err(_) => Ok(false),
    }
}

/// Parses the one-flag commands' shared `-c/--config` override, routing
/// `--help`/`-h` to that command's own rubrics (`help`) and usage errors to a
/// short pointer (`hint`). Returns the resolved config path, or the exit code
/// already printed by the parse.
fn parse_config_only(
    mut args: impl Iterator<Item = String>,
    help: &str,
    hint: &str,
) -> Result<PathBuf, ExitCode> {
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{hint}");
                    return Err(ExitCode::from(2));
                }
            },
            "--help" | "-h" => {
                println!("{help}");
                return Err(ExitCode::SUCCESS);
            }
            other => {
                eprintln!("unknown option: {other}{hint}");
                return Err(ExitCode::from(2));
            }
        }
    }
    Ok(config_path)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };

    match cmd.as_str() {
        "devices" => devices(args),
        "port" => port(args),
        "create" => create(args),
        "record" => record(args),
        "metronome" => metronome(args),
        "config" => config(args),
        "history" => history(args),
        "import" => import_audio(args),
        "audio" => libcli::audio(args),
        "project_audio" => libcli::project_audio(args),
        "sound" => libcli::sound(args),
        "soundbank" => libcli::soundbank(args),
        "plugin" => plugincli::plugin(args),
        "prompt" => plugincli::prompt(args),
        "wav" => wavcli::wav(args),
        "render" => render(args),
        "instrument" => instrument(args),
        "daemon" => daemon(args),
        "synth" => synth(args),
        "vkey" => vkey(args),
        "status" => status(args),
        "send" => send(args),
        "--help" | "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        "help" => help(args),
        "completions" => completions(args),
        other => {
            eprintln!("unknown command: {other}\n\ntry 'carma --help' for the command list");
            ExitCode::from(2)
        }
    }
}

/// `carma synth [-c <project.json>]`: the plugin host. Binds the midi
/// socket transport (the daemon's listener) and answers render windows:
/// frame-stamped note data in, rendered stereo audio out — the builtin tone
/// voice for stateless windows, loaded CLAP instruments from the project's
/// `instruments[]` registry over the session protocol. Runs foreground like
/// `carma daemon`; the daemon spawns it at start (override with
/// `CARMA_HOST`), and a hand run re-attaches a dead host.
fn synth(args: impl Iterator<Item = String>) -> ExitCode {
    let config_path =
        match parse_config_only(args, SYNTH_HELP, "\n\ntry 'carma synth --help' for usage") {
            Ok(p) => p,
            Err(code) => return code,
        };
    let socket = match audio_io::midi_socket_path(&config_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("synth failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    match synth::serve(&socket, &config_path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("synth: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma vkey [-c <project.json>]`: the raw-key terminal client. Prints its
/// keymap, maps computer keys to notes (octave shift, velocity, gate = key
/// hold), echoes every mapped press on its own screen, subscribes to
/// `state`/`position` and sends `note` on/off only while a midi take
/// records. Runs until Esc or Ctrl-C; a mapped press echoes its mapping
/// everywhere and is only sent while a midi take records (the daemon
/// frame-stamps the note and measures the gate).
fn vkey(args: impl Iterator<Item = String>) -> ExitCode {
    let config_path =
        match parse_config_only(args, VKEY_HELP, "\n\ntry 'carma vkey --help' for usage") {
            Ok(p) => p,
            Err(code) => return code,
        };
    let socket = match daemon::socket_path(&config_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("vkey failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let stream = match std::os::unix::net::UnixStream::connect(&socket) {
        Ok(s) => s,
        Err(_) => {
            eprintln!("no carma daemon on {}", socket.display());
            return ExitCode::FAILURE;
        }
    };
    let vkey = std::sync::Arc::new(std::sync::Mutex::new(vkey::Vkey::new()));
    println!("{}", vkey.lock().unwrap().keymap.help_text());
    let _ = std::io::Write::flush(&mut std::io::stdout());

    let quit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = std::sync::Arc::new(std::sync::Mutex::new(
        stream.try_clone().expect("clone vkey socket"),
    ));
    // The event reader owns the connection's reader side: it drains every
    // line — events and note/status responses alike — and on a `state`
    // transition re-queries `status` so the vkey knows exactly whether a
    // midi take is recording (the `state` event alone does not carry the
    // take kind). The socket dies with the daemon, which quits the client.
    let reader_vkey = std::sync::Arc::clone(&vkey);
    let reader_writer = std::sync::Arc::clone(&writer);
    let reader_quit = std::sync::Arc::clone(&quit);
    std::thread::spawn(move || {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(stream);
        // Opt into the event stream: `state` marks take boundaries and
        // `position` the session clock (subscribed per the client contract;
        // the take-kind query is `status`, sent below and on every state
        // transition the `state` event alone cannot answer).
        let mut sub = request("subscribe");
        if let protocol::Message::Request { events, .. } = &mut sub {
            *events = Some(vec!["state".into(), "position".into()]);
        }
        let _ = vkey_write(&reader_writer, sub);
        vkey_request_status(&reader_writer, &mut reader, &reader_vkey);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let envelope: protocol::Envelope = match serde_json::from_str(line.trim()) {
                        Ok(e) => e,
                        Err(_) => continue,
                    };
                    match envelope.message {
                        protocol::Message::State { state }
                            if state == "recording" || state == "count-off" =>
                        {
                            vkey_request_status(&reader_writer, &mut reader, &reader_vkey);
                        }
                        protocol::Message::State { .. } => {
                            reader_vkey.lock().unwrap().set_recording(false);
                        }
                        _ => {}
                    }
                }
            }
        }
        reader_quit.store(true, std::sync::atomic::Ordering::Release);
    });

    use crossterm::event::{
        Event, KeyCode, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    };
    if crossterm::terminal::enable_raw_mode().is_err() {
        eprintln!("vkey needs a terminal");
        return ExitCode::FAILURE;
    }
    let mut stdout = std::io::stdout();
    use std::io::Write;
    // Ask the terminal to report distinct press/repeat/release key events
    // (the kitty keyboard protocol's event types). Best-effort: a terminal
    // that ignores the query keeps sending plain presses, and the vkey only
    // switches to the event-type semantics once a `Repeat`/`Release` event
    // actually arrives (the proof the terminal distinguished them).
    let requested_event_types = crossterm::execute!(
        stdout,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES)
    )
    .is_ok();
    let _ = stdout.flush();
    // Whether the terminal has proven it reports event types (updated below
    // on the first `Repeat`/`Release`). Until then the vkey runs the
    // dumb-terminal fallback (a re-press closes the held note), so the line
    // below makes the live mode visible instead of indistinguishable from a
    // dead feature.
    println!("\rkeyboard: event types pending (fallback: re-press closes)");
    let _ = stdout.flush();
    let mut proven_event_types = false;
    loop {
        if quit.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        if !crossterm::event::poll(std::time::Duration::from_millis(100)).unwrap_or(false) {
            continue;
        }
        let Event::Key(key) = crossterm::event::read().unwrap() else {
            continue;
        };
        let KeyCode::Char(ch) = key.code else {
            if key.code == KeyCode::Esc {
                break;
            }
            continue;
        };
        if ch == 'c' && key.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }
        // A repeat or release event proves the terminal reports event types
        // (so a later press of an already-held key is a duplicate, not a
        // dumb-terminal re-press) — switch the model once, for good.
        if requested_event_types
            && !proven_event_types
            && matches!(key.kind, KeyEventKind::Repeat | KeyEventKind::Release)
        {
            proven_event_types = true;
            vkey.lock().unwrap().set_event_types(true);
            println!("\rkeyboard: event types");
            let _ = stdout.flush();
        }
        let kind = match key.kind {
            KeyEventKind::Press => vkey::KeyKind::Press,
            KeyEventKind::Repeat => vkey::KeyKind::Repeat,
            KeyEventKind::Release => vkey::KeyKind::Release,
        };
        let events = vkey.lock().unwrap().on_key(ch, kind);
        for event in events {
            match event {
                vkey::VkeyEvent::Echo(text) => {
                    // Raw mode leaves the ONLCR translation off (crossterm
                    // sets OPOST clear), so a bare `\n` moves the cursor down
                    // without returning to column 0 and every echo would land
                    // at the previous line's end column. A leading `\r` puts
                    // each echo on its own line.
                    println!("\r{text}");
                    let _ = stdout.flush();
                }
                vkey::VkeyEvent::NoteOn { pitch, velocity } => {
                    let mut r = request("note");
                    set_on(&mut r, true);
                    set_pitch(&mut r, u64::from(pitch));
                    set_velocity(&mut r, Some(u64::from(velocity)));
                    let _ = vkey_write(&writer, r);
                }
                vkey::VkeyEvent::NoteOff { pitch } => {
                    let mut r = request("note");
                    set_on(&mut r, false);
                    set_pitch(&mut r, u64::from(pitch));
                    let _ = vkey_write(&writer, r);
                }
            }
        }
    }
    if requested_event_types {
        let _ = crossterm::execute!(stdout, PopKeyboardEnhancementFlags);
        let _ = stdout.flush();
    }
    let _ = crossterm::terminal::disable_raw_mode();
    // The reader thread is not joined: it blocks on the daemon socket with
    // no read timeout, so joining would hang the quit until the daemon dies
    // (or never). Main returning exits the process, which terminates the
    // thread and closes the socket, telling the daemon this client left.
    ExitCode::SUCCESS
}

/// Writes one request line onto the shared vkey socket without waiting for
/// the response (the event reader drains it; note sends are fire-and-forget
/// by design — the daemon measures timing and the client never blocks).
fn vkey_write(
    writer: &std::sync::Mutex<std::os::unix::net::UnixStream>,
    r: protocol::Message,
) -> Result<(), String> {
    use std::io::Write;
    let mut stream = writer.lock().unwrap();
    let line = serde_json::to_string(&protocol::Envelope::new(r))
        .map_err(|e| format!("encode request: {e}"))?;
    writeln!(stream, "{line}").map_err(|e| format!("write request: {e}"))
}

/// Asks `status` on the shared vkey socket and, when the response arrives,
/// tells the vkey whether a midi take is currently recording (a take whose
/// result carries `take.track`). Called once at connect and whenever a
/// `state` event says a take is counting in or recording.
fn vkey_request_status(
    writer: &std::sync::Mutex<std::os::unix::net::UnixStream>,
    reader: &mut std::io::BufReader<std::os::unix::net::UnixStream>,
    vkey: &std::sync::Arc<std::sync::Mutex<vkey::Vkey>>,
) {
    use std::io::BufRead;
    let mut r = request("status");
    if let protocol::Message::Request { id, .. } = &mut r {
        *id = "vkey-status".into();
    }
    if vkey_write(writer, r).is_err() {
        return;
    }
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let envelope: protocol::Envelope = match serde_json::from_str(line.trim()) {
                    Ok(e) => e,
                    Err(_) => continue,
                };
                match envelope.message {
                    protocol::Message::Ok { id, result } if id == "vkey-status" => {
                        let take = result.get("take");
                        let midi_take = result["state"] == "recording"
                            && take
                                .and_then(|t| t.get("track"))
                                .and_then(serde_json::Value::as_str)
                                .is_some();
                        vkey.lock().unwrap().set_recording(midi_take);
                        return;
                    }
                    protocol::Message::Err { id, .. } if id.as_deref() == Some("vkey-status") => {
                        return;
                    }
                    // A note response or any other line crosses the status
                    // request; keep reading until the status answers.
                    _ => {}
                }
            }
        }
    }
}

/// `carma import <file>... [-c <project.json>]`: converts each input audio
/// file — a WAV at any supported coding/rate, or a compressed format
/// (mp3, ogg/vorbis, flac, aiff) — into `<project>/media/` as a 48 kHz /
/// 24-bit PCM WAV, appends one `sources[]` entry per file and prints a line
/// per import. An input that already is a 48k/24-bit WAV is copied without
/// re-encoding. Names keep the input basename (`-1`, `-2` … on collision;
/// `-48k` when the input already lives in `media/`). Runs in-process like
/// `create`/`config`, never through the daemon; a corrupt or undecodable
/// input fails the whole import with a message naming it, and the document
/// stays untouched.
fn import_audio(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma import --help' for usage";
    let mut config_path = PathBuf::from("project.json");
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{IMPORT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => files.push(PathBuf::from(other)),
        }
    }
    if files.is_empty() {
        eprintln!("import needs at least one file{HINT}");
        return ExitCode::from(2);
    }

    match import::import_audio(&config_path, &files) {
        Ok(imported) => {
            for r in imported {
                if r.converted {
                    println!(
                        "imported {} (converted: {} Hz -> {} Hz, 24-bit)",
                        r.path, r.input_rate, r.sample_rate
                    );
                } else {
                    println!(
                        "imported {} (copied: already {} Hz 24-bit PCM)",
                        r.path, r.sample_rate
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("import failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma render [--from <pos>] [--to <pos>] [--bars <bars>] [--output-dir
/// <dir>] [-c <project.json>]`: renders the project's playback timeline
/// non-realtime — no daemon, no device, no socket — to a 48 kHz / 24-bit
/// PCM WAV mixdown named after the project folder, into `--output-dir`
/// (default `<project>/render/`), overwriting existing files. Ranges follow
/// the render crate's contract; a render failure (unresolved position, an
/// empty or forever-looped range, a plan failure, or a write error, which
/// cleans up the partial file) exits non-zero with the cause named.
fn render(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma render --help' for usage";
    let mut opts = render::RenderOptions::default();
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--from" => match args.next() {
                Some(v) => opts.from = Some(v),
                None => {
                    eprintln!("missing value for --from{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--to" => match args.next() {
                Some(v) => opts.to = Some(v),
                None => {
                    eprintln!("missing value for --to{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--bars" => match args.next() {
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if n > 0 => opts.bars = Some(n),
                    _ => {
                        eprintln!("bars must be a positive whole number, got {v}{HINT}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for --bars{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--output-dir" => match args.next() {
                Some(v) => opts.output_dir = Some(PathBuf::from(v)),
                None => {
                    eprintln!("missing value for --output-dir{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--format" => match args.next() {
                Some(v) => match render::RenderFormat::parse(&v) {
                    Ok(f) => opts.format = f,
                    Err(_) => {
                        eprintln!("{v}: unknown --format value{HINT}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for --format{HINT}");
                    return ExitCode::from(2);
                }
            },
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{RENDER_HELP}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }
    if opts.to.is_some() && opts.bars.is_some() {
        eprintln!("--to and --bars both set an end; give only one{HINT}");
        return ExitCode::from(2);
    }
    match render::render_offline(&config_path, &opts) {
        Ok(result) => {
            println!(
                "rendered {} ({} frames)",
                result.mixdown.display(),
                result.frames
            );
            for stem in &result.stems {
                println!("stem {}", stem.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("render failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma instrument [add|list] [-c <project.json>]`: registers an external
/// CLAP library into the project's `instruments[]` registry (copying it into
/// the shared `~/.carma/instruments/` store and pinning its descriptor) or
/// lists the registered entries. Both are direct project writes, like
/// `carma import` — no daemon.
fn instrument(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing instrument subcommand\n\ntry 'carma instrument --help' for usage");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "add" => instrument_add(args),
        "list" => instrument_list(args),
        "--help" | "-h" => {
            println!("{INSTRUMENT_HELP}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!(
                "unknown instrument subcommand: {other}\n\ntry 'carma instrument --help' for usage"
            );
            ExitCode::from(2)
        }
    }
}

/// `carma instrument add <library.clap> [--id <id>] [--plugin <id>]`: validates
/// the project and the library, copies it into the shared `~/.carma/instruments/`
/// store, and appends the registry entry (refusing a duplicate id and an
/// unknown plugin id). Prints the registered entry plus every descriptor the
/// library exposes.
fn instrument_add(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma instrument add --help' for usage";
    let mut config_path = PathBuf::from("project.json");
    let mut id: Option<String> = None;
    let mut plugin: Option<String> = None;
    let mut library: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" | "--id" | "--plugin" => match args.next() {
                Some(v) => {
                    if arg == "-c" || arg == "--config" {
                        config_path = PathBuf::from(v);
                    } else if arg == "--id" {
                        id = Some(v);
                    } else {
                        plugin = Some(v);
                    }
                }
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{INSTRUMENT_ADD_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => {
                if library.is_some() {
                    eprintln!("unexpected extra argument: {other}{HINT}");
                    return ExitCode::from(2);
                }
                library = Some(PathBuf::from(other));
            }
        }
    }
    let Some(library) = library else {
        eprintln!("instrument add needs a library file{HINT}");
        return ExitCode::from(2);
    };
    match instrument::register(&config_path, &library, id.as_deref(), plugin.as_deref()) {
        Ok(registered) => {
            println!(
                "registered {} format clap path {} plugin {}",
                registered.id,
                registered.path,
                registered.plugin.as_deref().unwrap_or("(first descriptor)")
            );
            println!("library exposes:");
            for (descriptor, name) in &registered.descriptors {
                println!("  {descriptor}  {name}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("instrument add failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma instrument list [-c <project.json>]`: prints one tab-separated line
/// per registered instrument (id, format, path, plugin or `-`).
fn instrument_list(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma instrument list --help' for usage";
    let config_path = match parse_config_only(args, INSTRUMENT_LIST_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    match instrument::list(&config_path) {
        Ok(entries) => {
            if entries.is_empty() {
                println!("(no instruments registered)");
            }
            for entry in entries {
                println!(
                    "{}\t{}\t{}\t{}",
                    entry.id.as_deref().unwrap_or(""),
                    entry.format.as_deref().unwrap_or(""),
                    entry.path.as_deref().unwrap_or(""),
                    entry.plugin.as_deref().unwrap_or("-")
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("instrument list failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma daemon [-c <project.json>]`: runs the long-lived daemon in the
/// foreground, binding the control socket and serving JSONL requests until
/// SIGINT/SIGTERM. Fail-fast on a bad project file and on a second daemon
/// already holding the project's socket.
fn daemon(args: impl Iterator<Item = String>) -> ExitCode {
    let config_path =
        match parse_config_only(args, DAEMON_HELP, "\n\ntry 'carma daemon --help' for usage") {
            Ok(p) => p,
            Err(code) => return code,
        };

    let socket = match daemon::socket_path(&config_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("daemon failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut d = match daemon::Daemon::start(&config_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("daemon failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}", socket.display());
    match d.run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("daemon failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma status [-c <project.json>]`: prints the daemon's status snapshot
/// (the `result` of the `status` request) as compact JSON, or fails fast
/// without a daemon.
fn status(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma status --help' for usage";
    let (file, positionals) = match split_config_args(args, STATUS_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }
    match send_cmd(&file, request("status")) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma send <cmd> [-c <project.json>]`: thin client forwarding one command
/// to the running daemon and printing the response's `result`. `record` starts
/// a take (first declared input alias, default `media/` destination), `play` starts a
/// clip-playback session (or resumes a paused one), `pause` freezes the
/// running playback session, `stop` ends whatever is active; all fail fast
/// without a daemon or on an `err` response.
fn send(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(cmd) = args.next() else {
        eprintln!("missing command for send\n\ntry 'carma send --help' for usage");
        return ExitCode::from(2);
    };
    match cmd.as_str() {
        "status" => status(args),
        "record" => send_record(args),
        "note" => send_note(args),
        "play" => send_play(args),
        "pause" => send_fixed("pause", args),
        "stop" => send_fixed("stop", args),
        "move" => send_move(args),
        "autom" => send_autom(args),
        "reload" => send_reload(args),
        "--help" | "-h" => {
            println!("{SEND_HELP}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown send command: {other}\n\ntry 'carma send --help' for usage");
            ExitCode::from(2)
        }
    }
}

/// `carma send reload [-c <project.json>]`: tells a running daemon to force a
/// full re-read of the project document (the manual fallback for hand-edited
/// files). Mirrors `carma status` argument handling (only the shared
/// `-c/--config` override) and fails fast without a daemon or on an `err`
/// response.
fn send_reload(args: impl Iterator<Item = String>) -> ExitCode {
    send_fixed("reload", args)
}

/// Sends `record` to the daemon, accepting the shared `-c/--config` override,
/// an explicit `--input-port <alias>` (synonymous with `-p/--port`) selecting a
/// hardware input alias or an output alias for its monitor, and `--track <id>`
/// to record into a track: a midi target starts
/// the notes-only take (which refuses an input port — the daemon enforces
/// that), an audio target records the normal audio take and appends its clip
/// to that track at stop (its input port applies like any audio take). Prints
/// the response's `result` on success. Options may appear in any order; other
/// options and stray positionals are usage errors. The daemon itself refuses
/// an unknown port or track before anything starts.
fn send_record(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma send record --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut port: Option<String> = None;
    let mut track: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" | "-p" | "--port" | "--input-port" | "--track" => match args.next() {
                Some(v) => {
                    if arg == "-c" || arg == "--config" {
                        file = PathBuf::from(v);
                    } else if arg == "--track" {
                        track = Some(v);
                    } else {
                        port = Some(v);
                    }
                }
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{SEND_RECORD_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }
    let mut r = request("record");
    set_port(&mut r, port);
    set_track(&mut r, track);
    match send_cmd(&file, r) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma send note <on|off> <pitch> [<velocity>] [-c <project.json>]`:
/// pushes one live note into the running notes-only take: `on` requires a
/// velocity 0-127 (the note's velocity), `off` closes the pending note on the
/// pitch. The daemon refuses when no notes-only take runs (idle, playing, or
/// recording an audio take). Prints the response's `result` on success and
/// fails fast without a daemon or on an `err` response.
fn send_note(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma send note --help' for usage";
    let (file, positionals) = match split_config_args(args, SEND_NOTE_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let on = match positionals.first().map(String::as_str) {
        Some("on") => true,
        Some("off") => false,
        _ => {
            eprintln!("note requires on|off{HINT}");
            return ExitCode::from(2);
        }
    };
    let pitch: u64 = match positionals.get(1) {
        Some(p) => match p.parse() {
            Ok(v) if v <= 127 => v,
            _ => {
                eprintln!("note pitch must be 0-127{HINT}");
                return ExitCode::from(2);
            }
        },
        None => {
            eprintln!("note requires a pitch{HINT}");
            return ExitCode::from(2);
        }
    };
    let velocity: Option<u64> = match positionals.get(2) {
        Some(v) => match v.parse() {
            Ok(n) if n <= 127 => Some(n),
            _ => {
                eprintln!("note velocity must be 0-127{HINT}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if on && velocity.is_none() {
        eprintln!("note on requires a velocity{HINT}");
        return ExitCode::from(2);
    }
    if let Some(extra) = positionals.get(3) {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }
    let mut r = request("note");
    set_on(&mut r, on);
    set_pitch(&mut r, pitch);
    set_velocity(&mut r, velocity);
    match send_cmd(&file, r) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Sends `play` to the daemon, accepting the shared `-c/--config` override
/// and `--arm-automation`, which marks the session as a capture pass: `send
/// autom` during it gathers the episode its stop merges into the document.
/// Without the flag the moves are auditioned and discarded. Prints the
/// response's `result` on success.
fn send_play(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma send play --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut arm = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--arm-automation" => arm = true,
            "--help" | "-h" => {
                println!("{SEND_PLAY_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }
    let mut r = request("play");
    set_arm(&mut r, arm);
    match send_cmd(&file, r) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma send move <pos> [-c <project.json>]`: tells a running daemon to set
/// the transport position from an absolute frame or a musical
/// `bar.beat[.subdiv]` position; `pos` is one positional argument on the
/// wire. Accepts only the shared `-c/--config` override; a missing or extra
/// argument is a usage error.
fn send_move(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma send move --help' for usage";
    let (file, positionals) = match split_config_args(args, SEND_MOVE_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() != 1 {
        eprintln!("move requires exactly one position (e.g. `3.2` or `100000`){HINT}");
        return ExitCode::from(2);
    }
    let pos = positionals[0].clone();
    let mut r = request("move");
    set_pos(&mut r, pos);
    match send_cmd(&file, r) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma send autom <target> <value> [-c <project.json>]`: tells the running
/// daemon to feed one live automation value for `target` (`tracks|<buses>.<id>
/// .<gain|pan>`) into the running playback session. `<value>` is a number; the
/// daemon refuses when no session is playing — including while a recording
/// take runs, since only an armed playback pass captures automation — or on
/// an unknown target. Accepts only the shared `-c/--config` override; a
/// missing or extra argument is a usage error.
fn send_autom(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma send autom --help' for usage";
    let (file, positionals) = match split_config_args(args, SEND_AUTOM_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() != 2 {
        eprintln!("autom requires a target (tracks|buses.<id>.<gain|pan>) and a value{HINT}");
        return ExitCode::from(2);
    }
    let value: f64 = match positionals[1].parse() {
        Ok(v) => v,
        Err(_) => {
            eprintln!("autom value must be a number, got {}{HINT}", positionals[1]);
            return ExitCode::from(2);
        }
    };
    let mut r = request("autom");
    set_target(&mut r, positionals[0].clone());
    set_value(&mut r, value);
    match send_cmd(&file, r) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Sends a fixed command (no extra options) to the daemon, mirrors `carma
/// status` argument handling (only the shared `-c/--config` override), and
/// prints the response's `result` on success.
fn send_fixed(cmd: &str, args: impl Iterator<Item = String>) -> ExitCode {
    let (help, hint) = match cmd {
        "pause" => (
            SEND_PAUSE_HELP,
            "\n\ntry 'carma send pause --help' for usage",
        ),
        "stop" => (SEND_STOP_HELP, "\n\ntry 'carma send stop --help' for usage"),
        "reload" => (
            SEND_RELOAD_HELP,
            "\n\ntry 'carma send reload --help' for usage",
        ),
        _ => (
            SEND_HELP,
            "\n\ntry 'carma send --help' for the command list",
        ),
    };
    let (file, positionals) = match split_config_args(args, help, hint) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}{hint}");
        return ExitCode::from(2);
    }
    match send_cmd(&file, request(cmd)) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// A request message with every optional field defaulted, so each command
/// wrapper sets only the fields its command carries via the `set_*` helpers
/// below. `id` is fixed per process. A new protocol field is added here plus
/// one `set_*` helper — never to [`send_cmd`]'s signature, whose wire shape
/// lives in `protocol::Message`, not in its parameters.
fn request(cmd: &str) -> protocol::Message {
    protocol::Message::Request {
        id: format!("{}", std::process::id()),
        cmd: cmd.to_string(),
        events: None,
        port: None,
        key: None,
        pos: None,
        target: None,
        value: None,
        arm: None,
        track: None,
        on: None,
        pitch: None,
        velocity: None,
    }
}

/// Sets the optional [`protocol::Message::Request`] field named by each
/// helper on a request built by [`request`]. A no-op on any other message;
/// only [`request`] output reaches these, so the let-else guard in
/// [`send_cmd`] is the backstop for misuse.
fn set_port(r: &mut protocol::Message, port: Option<String>) {
    if let protocol::Message::Request { port: p, .. } = r {
        *p = port;
    }
}

fn set_track(r: &mut protocol::Message, track: Option<String>) {
    if let protocol::Message::Request { track: t, .. } = r {
        *t = track;
    }
}

fn set_on(r: &mut protocol::Message, on: bool) {
    if let protocol::Message::Request { on: o, .. } = r {
        *o = Some(on);
    }
}

fn set_pitch(r: &mut protocol::Message, pitch: u64) {
    if let protocol::Message::Request { pitch: p, .. } = r {
        *p = Some(pitch);
    }
}

fn set_velocity(r: &mut protocol::Message, velocity: Option<u64>) {
    if let protocol::Message::Request { velocity: v, .. } = r {
        *v = velocity;
    }
}

fn set_pos(r: &mut protocol::Message, pos: String) {
    if let protocol::Message::Request { pos: p, .. } = r {
        *p = Some(pos);
    }
}

fn set_target(r: &mut protocol::Message, target: String) {
    if let protocol::Message::Request { target: t, .. } = r {
        *t = Some(target);
    }
}

fn set_value(r: &mut protocol::Message, value: f64) {
    if let protocol::Message::Request { value: v, .. } = r {
        *v = Some(value);
    }
}

fn set_arm(r: &mut protocol::Message, arm: bool) {
    if let protocol::Message::Request { arm: a, .. } = r {
        *a = arm.then_some(true);
    }
}

fn set_key(r: &mut protocol::Message, key: String) {
    if let protocol::Message::Request { key: k, .. } = r {
        *k = Some(key);
    }
}

/// Sends one prebuilt request message to the daemon over the project's
/// control socket and returns the `result` of its `ok` response. Anything
/// but a `Request` message is a caller bug and fails fast; a missing daemon
/// is a clear error too, never a hang.
fn send_cmd(
    config_path: &std::path::Path,
    request: protocol::Message,
) -> Result<serde_json::Value, String> {
    let socket = daemon::socket_path(config_path).map_err(|e| e.to_string())?;
    match request_daemon(config_path, request, None)? {
        Some(result) => Ok(result),
        None => Err(format!("no carma daemon on {}", socket.display())),
    }
}

/// Sends one request over the project's control socket. `Ok(None)` means no
/// daemon was reachable; a reachable peer is bounded by `timeout` when given.
fn request_daemon(
    config_path: &std::path::Path,
    request: protocol::Message,
    timeout: Option<std::time::Duration>,
) -> Result<Option<serde_json::Value>, String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let socket = daemon::socket_path(config_path).map_err(|e| e.to_string())?;
    let mut stream = match UnixStream::connect(&socket) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    if let Some(timeout) = timeout {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| format!("set socket timeout: {e}"))?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| format!("set socket timeout: {e}"))?;
    }
    let protocol::Message::Request { id, .. } = &request else {
        return Err("internal: send_cmd expects a request message".into());
    };
    let id = id.clone();
    let request = protocol::Envelope::new(request);
    let line = serde_json::to_string(&request).map_err(|e| format!("encode request: {e}"))?;
    writeln!(stream, "{line}").map_err(|e| format!("write request: {e}"))?;
    let mut out = String::new();
    BufReader::new(stream)
        .read_line(&mut out)
        .map_err(|e| format!("read response: {e}"))?;
    let envelope: protocol::Envelope =
        serde_json::from_str(&out).map_err(|e| format!("decode response: {e}"))?;
    if envelope.v != protocol::VERSION {
        return Err(format!(
            "daemon protocol version mismatch: got {}",
            envelope.v
        ));
    }
    match envelope.message {
        protocol::Message::Ok { id: rid, result } if rid == id => Ok(Some(result)),
        protocol::Message::Err { error, .. } => Err(error),
        _ => Err("daemon sent an unexpected response".to_string()),
    }
}

/// Dispatches `carma history list|restore|undo|redo`, sharing the `-c/--config`
/// override (default `./project.json`).
fn history(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing history subcommand (list|restore|undo|redo)\n\ntry 'carma history --help' for usage");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "list" => history_list(args),
        "restore" => history_restore(args),
        "undo" => history_move(args, true),
        "redo" => history_move(args, false),
        "--help" | "-h" => {
            println!("{HISTORY_HELP}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!(
                "unknown history subcommand: {other}\n\ntry 'carma history --help' for usage"
            );
            ExitCode::from(2)
        }
    }
}

fn history_list(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma history list --help' for usage";
    let (file, positionals) = match split_config_args(args, HISTORY_LIST_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }
    match config::list_history(&file) {
        Ok(timestamps) => match serde_json::to_string(&timestamps) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("history list failed: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("history list failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn history_restore(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma history restore --help' for usage";
    let (file, positionals) = match split_config_args(args, HISTORY_RESTORE_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut positionals = positionals.into_iter();
    let Some(ts) = positionals.next() else {
        eprintln!("missing timestamp for history restore{HINT}");
        return ExitCode::from(2);
    };
    if let Some(extra) = positionals.next() {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }
    if let Err(e) = config::check_restore_history(&file, &ts) {
        eprintln!("history restore failed: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = ensure_daemon_stopped(&file) {
        eprintln!("history restore failed: {e}");
        return ExitCode::FAILURE;
    }
    match config::restore_history(&file, &ts) {
        Ok(ts) => {
            println!("restored {ts}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("history restore failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn history_move(args: impl Iterator<Item = String>, undo: bool) -> ExitCode {
    let (help, hint, cmd) = if undo {
        (
            HISTORY_UNDO_HELP,
            "\n\ntry 'carma history undo --help' for usage",
            "undo",
        )
    } else {
        (
            HISTORY_REDO_HELP,
            "\n\ntry 'carma history redo --help' for usage",
            "redo",
        )
    };
    let (file, positionals) = match split_config_args(args, help, hint) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}{hint}");
        return ExitCode::from(2);
    }
    let preflight = if undo {
        config::check_undo_history(&file)
    } else {
        config::check_redo_history(&file)
    };
    if let Err(e) = preflight {
        eprintln!("history {cmd} failed: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = ensure_daemon_stopped(&file) {
        eprintln!("history {cmd} failed: {e}");
        return ExitCode::FAILURE;
    }
    let applied = if undo {
        config::undo_history(&file)
    } else {
        config::redo_history(&file)
    };
    match applied {
        Ok(ts) => {
            println!("restored {ts}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("history {cmd} failed: {e}");
            ExitCode::FAILURE
        }
    }
}

const HISTORY_DAEMON_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Stops an active daemon session before a history swap. No daemon or an idle
/// daemon proceeds; a failed, malformed or timed-out status/stop aborts.
fn ensure_daemon_stopped(config_path: &std::path::Path) -> Result<(), String> {
    let status = match request_daemon(config_path, request("status"), Some(HISTORY_DAEMON_TIMEOUT))?
    {
        Some(status) => status,
        None => return Ok(()),
    };
    let state = status
        .get("state")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match state {
        "idle" => Ok(()),
        "count-off" | "recording" | "playing" | "paused" => {
            match request_daemon(config_path, request("stop"), Some(HISTORY_DAEMON_TIMEOUT))? {
                Some(_) => Ok(()),
                None => Err("daemon closed before stopping the active session".into()),
            }
        }
        other => Err(format!(
            "daemon reported unknown state {other:?}; refusing to swap"
        )),
    }
}

/// Prints the input/output device surface as one JSON array, e.g.
/// `[{"name":"Headphones","direction":"output","hardware_channels":[1,2]}]`.
fn devices(mut args: impl Iterator<Item = String>) -> ExitCode {
    if let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("{DEVICES_HELP}");
            return ExitCode::SUCCESS;
        }
        eprintln!("unknown option: {arg}\n\ntry 'carma devices --help' for usage");
        return ExitCode::from(2);
    }
    match CarmaEngine::devices_json() {
        Ok(list) => {
            println!("{}", serde_json::to_string(&list).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("failed to list devices: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma port list|bind|unbind`: manages the machine-local device binding
/// catalog without a project or daemon; every successful command prints the
/// resulting catalog JSON.
fn port(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing port subcommand\n\ntry 'carma port --help' for usage");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "--help" | "-h" => {
            println!("{PORT_HELP}");
            ExitCode::SUCCESS
        }
        "list" => port_list(args),
        "bind" => port_bind(args),
        "unbind" => port_unbind(args),
        other => {
            eprintln!("unknown port subcommand: {other}\n\ntry 'carma port --help' for usage");
            ExitCode::from(2)
        }
    }
}

fn port_list(mut args: impl Iterator<Item = String>) -> ExitCode {
    if let Some(arg) = args.next() {
        return match arg.as_str() {
            "--help" | "-h" => {
                println!("{PORT_LIST_HELP}");
                ExitCode::SUCCESS
            }
            other => {
                eprintln!("unknown option: {other}\n\ntry 'carma port list --help' for usage");
                ExitCode::from(2)
            }
        };
    }
    match config::load_catalog() {
        Ok(catalog) => {
            println!("{}", catalog.to_json_string());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn port_bind(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma port bind --help' for usage";
    let mut positionals: Vec<String> = Vec::new();
    let mut device: Option<String> = None;
    let mut channels: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{PORT_BIND_HELP}");
                return ExitCode::SUCCESS;
            }
            "--device" => match args.next() {
                Some(v) => device = Some(v),
                None => {
                    eprintln!("missing value for --device{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--channels" => match args.next() {
                Some(v) => channels = Some(v),
                None => {
                    eprintln!("missing value for --channels{HINT}");
                    return ExitCode::from(2);
                }
            },
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => positionals.push(other.to_string()),
        }
    }
    if positionals.len() != 2 {
        eprintln!("expected: carma port bind input|output <alias> --device <selector>{HINT}");
        return ExitCode::from(2);
    }
    let direction = match config::BindingDirection::parse(&positionals[0]) {
        Some(d) => d,
        None => {
            eprintln!("direction must be input or output{HINT}");
            return ExitCode::from(2);
        }
    };
    let alias = &positionals[1];
    if alias.is_empty() {
        eprintln!("alias must not be empty{HINT}");
        return ExitCode::from(2);
    }
    let Some(selector) = device else {
        eprintln!("missing --device <selector>{HINT}");
        return ExitCode::from(2);
    };
    let devices = match CarmaEngine::list_devices() {
        Ok(list) => list,
        Err(e) => {
            eprintln!("error: failed to list devices: {e}");
            return ExitCode::FAILURE;
        }
    };
    let selected = match resolve_port_device(&devices, direction, &selector) {
        Ok(device) => device,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let channel_list = match channels {
        Some(raw) => match parse_channels(&raw) {
            Ok(list) => list,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => selected.hardware_channels.clone(),
    };
    if channel_list.is_empty() {
        eprintln!("error: channels must not be empty");
        return ExitCode::FAILURE;
    }
    if let Some(bad) = channel_list
        .iter()
        .find(|ch| !selected.hardware_channels.contains(ch))
    {
        eprintln!(
            "error: channel {bad} is not available on {} ({}); hardware channels: {:?}",
            selected.key, selected.description, selected.hardware_channels
        );
        return ExitCode::FAILURE;
    }
    let binding = config::PortBinding {
        device_key: selected.key.clone(),
        device: selected.description.clone(),
        channels: channel_list,
    };
    match config::bind_port(&config::ports_catalog_path(), direction, alias, binding) {
        Ok(catalog) => {
            println!("{}", catalog.to_json_string());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn port_unbind(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma port unbind --help' for usage";
    let mut positionals: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{PORT_UNBIND_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => positionals.push(other.to_string()),
        }
    }
    if positionals.len() != 1 {
        eprintln!("expected: carma port unbind <alias>{HINT}");
        return ExitCode::from(2);
    }
    match config::unbind_port(&config::ports_catalog_path(), &positionals[0]) {
        Ok(catalog) => {
            println!("{}", catalog.to_json_string());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn parse_channels(raw: &str) -> Result<Vec<u32>, String> {
    if raw.trim().is_empty() {
        return Err("channels must not be empty".into());
    }
    let mut channels = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        let n: u32 = part.parse().map_err(|_| {
            format!("invalid channel \"{part}\": channels must be positive 1-based integers")
        })?;
        if n == 0 {
            return Err("channels must be positive 1-based integers".into());
        }
        if channels.contains(&n) {
            return Err(format!("channels must not repeat: {n}"));
        }
        channels.push(n);
    }
    Ok(channels)
}

fn resolve_port_device<'a>(
    devices: &'a [audio_io::Device],
    direction: config::BindingDirection,
    selector: &str,
) -> Result<&'a audio_io::Device, String> {
    let matches_direction = |d: &audio_io::Device| match direction {
        config::BindingDirection::Input => d.direction == audio_io::Direction::Input,
        config::BindingDirection::Output => d.direction == audio_io::Direction::Output,
    };
    let label = match direction {
        config::BindingDirection::Input => "input",
        config::BindingDirection::Output => "output",
    };
    let in_direction: Vec<&audio_io::Device> =
        devices.iter().filter(|d| matches_direction(d)).collect();
    let hardware: Vec<&audio_io::Device> = in_direction
        .iter()
        .copied()
        .filter(|d| d.kind == audio_io::DeviceKind::Hardware)
        .collect();
    let matches_selector = |d: &&audio_io::Device| {
        d.key == selector || d.name == selector || d.description == selector
    };
    let matched: Vec<&audio_io::Device> = hardware
        .iter()
        .copied()
        .filter(|d| matches_selector(d))
        .collect();
    if matched.len() == 1 {
        return Ok(matched[0]);
    }
    if direction == config::BindingDirection::Input && matched.is_empty() {
        let monitor_match = in_direction
            .iter()
            .copied()
            .any(|d| d.kind == audio_io::DeviceKind::Monitor && matches_selector(&d));
        if monitor_match {
            return Err("monitor devices cannot be bound as inputs; bind the output and capture -p <output alias>".into());
        }
    }
    let candidates = |list: &[&audio_io::Device]| {
        if list.is_empty() {
            "none".to_string()
        } else {
            list.iter()
                .map(|d| format!("{} ({})", d.key, d.description))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    if matched.len() > 1 {
        return Err(format!(
            "selector \"{selector}\" matches multiple hardware {label}s: {}",
            candidates(&matched)
        ));
    }
    Err(format!(
        "no hardware {label} matches selector \"{selector}\"; live hardware {label}s: {}",
        candidates(&hardware)
    ))
}

/// `carma create [<path>] <name>`: scaffolds `<path>/<slug>/project.json`
/// (with <path> defaulting to `~/.carma/projects`, the well-known data
/// root) and prints the created file's path. `carma create midi-track` and
/// `carma create audio-track` route to the track authoring commands instead
/// (append a track to a project).
fn create(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma create --help' for usage";
    let first = args.next();
    if first.as_deref() == Some("midi-track") {
        return create_midi_track(args);
    }
    if first.as_deref() == Some("audio-track") {
        return create_audio_track(args);
    }
    if first.as_deref() == Some("--help") || first.as_deref() == Some("-h") {
        println!("{CREATE_HELP}");
        return ExitCode::SUCCESS;
    }
    // One positional = the project name, scaffolded under the default
    // projects directory; two = an explicit <path> <name>.
    let (base, name) = match first {
        Some(first) => match args.next() {
            Some(second) => (PathBuf::from(first), second),
            None => (config::default_projects_dir(), first),
        },
        None => {
            eprintln!("missing project name for create{HINT}");
            return ExitCode::from(2);
        }
    };
    if let Some(extra) = args.next() {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }

    match CarmaEngine::create_project(&base, &name) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("create failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma create midi-track [-c <project.json>] [--output <bus_id>]`: appends
/// an empty `"type":"midi"` track to the project (wired to the named bus,
/// or the document's first one) and prints the new track's id. A direct
/// document write like `create`/`import` — no daemon required; when one is up
/// the append is announced with a `config tracks[<index>]` notify (a live-
/// replan key), and no daemon is not an error.
fn create_midi_track(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma create midi-track --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut output: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--output" | "-o" => match args.next() {
                Some(v) => output = Some(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{CREATE_MIDI_TRACK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }
    match config::append_midi_track(&file, output.as_deref()) {
        Ok((id, index)) => {
            println!("{id}");
            // Best-effort: a daemon picks the track up by re-planning; one
            // not running simply ignores the notify.
            let _ = send_config_notify(&file, &format!("tracks[{index}]"));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("create midi-track failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma create audio-track [--source <source_id>] [--output <bus_id>]
/// [-c <project.json>]`: appends an `"type":"audio"` track to the project
/// (wired to the named bus, or the document's first one) and prints the new
/// track's id. A direct document write like `create`/`import` — no daemon
/// required; when one is up the append is announced with a `config
/// tracks[<index>]` notify (a live-replan key), and no daemon is not an
/// error. With `--source`, the track is scaffolded with one playable clip at
/// audio-tick position 0 referencing the source (its `length` is the source's
/// full recorded frames), so a just-recorded take plays back immediately; an
/// unknown source or one without a `frames` length is refused.
fn create_audio_track(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma create audio-track --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut output: Option<String> = None;
    let mut source: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--source" => match args.next() {
                Some(v) => source = Some(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--output" | "-o" => match args.next() {
                Some(v) => output = Some(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{CREATE_AUDIO_TRACK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }
    match config::append_audio_track(&file, output.as_deref(), source.as_deref()) {
        Ok((id, index)) => {
            println!("{id}");
            // Best-effort: a daemon picks the track up by re-planning; one
            // not running simply ignores the notify.
            let _ = send_config_notify(&file, &format!("tracks[{index}]"));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("create audio-track failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn record(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma record --help' for usage";
    let mut port: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--port" | "--input-port" => match args.next() {
                Some(v) => port = Some(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "-o" | "--output" | "--out" => match args.next() {
                Some(v) => out = Some(PathBuf::from(v)),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{RECORD_HELP}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }

    // Test-only capture hook (see [`capture_fake`]): the built-in fake source
    // and sink stand in for every device so the project-record scenarios run
    // without hardware. Port routing still validates against the project file.
    let fake_capture = match capture_fake() {
        Ok(b) => b,
        Err(code) => return code,
    };

    let plan =
        match CarmaEngine::plan_record(&config_path, port.as_deref(), out.as_deref(), fake_capture)
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("record failed: {e}");
                return ExitCode::FAILURE;
            }
        };
    let out = plan.out_path.clone();
    let input_name = plan.input_port_name.clone();
    let line = plan.line;
    let mut engine = plan.engine;

    println!(
        "recording from {} to {} — press Ctrl-C to stop\n",
        input_name,
        out.display()
    );

    // Live per-beat indicator: `.` for other beats, `|` for the downbeat once
    // recording has started, and `\` for the downbeat still inside the
    // count-off pre-roll, so it is visually obvious when the count-off ends and
    // the take begins. Flushed with no newline. Only active when the metronome
    // is engaged. (`in_count_off` marks the count-off phase.)
    let per_beat: Option<Box<dyn FnMut(bool, bool) + Send>> = if line.is_some() {
        use std::io::Write;
        Some(Box::new(|downbeat, in_count_off| {
            let mut stdout = std::io::stdout().lock();
            let glyph = if downbeat {
                if in_count_off {
                    "\\"
                } else {
                    "|"
                }
            } else {
                "."
            };
            let _ = write!(stdout, "{glyph}");
            let _ = stdout.flush();
        }))
    } else {
        None
    };

    if let Err(e) = engine.record_with_metronome(&out, line.as_ref(), per_beat) {
        // A write error/disk-full mid-take: the partial file was finalized,
        // but the take did not complete, so this is a failure.
        println!();
        eprintln!("recording failed: {e}");
        return ExitCode::FAILURE;
    }

    println!();
    let status = engine.status();
    println!(
        "wrote {} frames ({}s stereo {}Hz 24-bit) to {}",
        status.written_frames,
        status.written_frames as f64 / SAMPLE_RATE as f64,
        SAMPLE_RATE,
        out.display()
    );
    ExitCode::SUCCESS
}

/// `carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]`: plays
/// the metronome click to the project's resolved `metronome.output.port`
/// output with no recording, until Ctrl-C or `--bars` whole bars. Reuses the
/// `-c/--config` override (default `./project.json`) and fails fast like
/// `record` on a bad project file or an unresolved output port.
fn metronome(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma metronome --help' for usage";
    let mut config_path = PathBuf::from("project.json");
    let mut bpm: Option<f64> = None;
    let mut bars: Option<u64> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--bpm" => match args.next() {
                Some(v) => match v.parse::<f64>() {
                    Ok(n) if n > 0.0 => bpm = Some(n),
                    _ => {
                        eprintln!("invalid --bpm value: {v}{HINT}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--bars" => match args.next() {
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if n >= 1 => bars = Some(n),
                    _ => {
                        eprintln!("invalid --bars value: {v}{HINT}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for {arg}{HINT}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{METRONOME_HELP}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}{HINT}");
                return ExitCode::from(2);
            }
        }
    }

    // Test-only capture hook (see [`capture_fake`]): swap every device for the
    // fake surface so the standalone-metronome scenarios run without hardware.
    let fake_capture = match capture_fake() {
        Ok(b) => b,
        Err(code) => return code,
    };

    let plan = match CarmaEngine::plan_metronome(&config_path, bpm, fake_capture) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("metronome failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut engine = plan.engine;
    let line = plan.line;

    println!("metronome — playing to the routed output port, press Ctrl-C to stop\n");

    // Live per-beat indicator: `.` for other beats, `|` for the downbeat. No
    // count-off distinction: a standalone metronome has no recording phase.
    // Flushed with no newline.
    let per_beat: Option<Box<dyn FnMut(bool, bool) + Send>> = {
        use std::io::Write;
        Some(Box::new(|downbeat, _in_count_off| {
            let mut stdout = std::io::stdout().lock();
            let glyph = if downbeat { "|" } else { "." };
            let _ = write!(stdout, "{glyph}");
            let _ = stdout.flush();
        }))
    };

    if let Err(e) = engine.run_metronome(line, bars, per_beat) {
        println!();
        eprintln!("metronome failed: {e}");
        return ExitCode::FAILURE;
    }
    println!();
    ExitCode::SUCCESS
}

/// Dispatches `carma config get|set`, sharing the `-c/--config` override
/// (default `./project.json`). Both subcommands error when the file is absent.
fn config(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing config subcommand (get|set)\n\ntry 'carma config --help' for usage");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "get" => config_get(args),
        "set" => config_set(args),
        "--help" | "-h" => {
            println!("{CONFIG_HELP}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown config subcommand: {other}\n\ntry 'carma config --help' for usage");
            ExitCode::from(2)
        }
    }
}

fn config_get(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma config get --help' for usage";
    let (file, positionals) = match split_config_args(args, CONFIG_GET_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() > 1 {
        eprintln!("unexpected extra argument: {}{HINT}", positionals[1]);
        return ExitCode::from(2);
    }
    let path = positionals.into_iter().next();

    match config::get_value(&file, path.as_deref()) {
        Ok(Some(value)) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Ok(None) => {
            let p = path.as_deref().unwrap_or_default();
            eprintln!("config path not found: {p}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("failed to read config: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Splits a config subcommand's arguments into the `-c/--config` file override
/// and the positional arguments, stopping on the first parsing error.
fn split_config_args(
    args: impl Iterator<Item = String>,
    help: &str,
    hint: &str,
) -> Result<(PathBuf, Vec<String>), ExitCode> {
    let mut file = PathBuf::from("project.json");
    let mut positionals = Vec::new();
    let mut items: Vec<String> = args.collect();
    let mut it = items.drain(..);
    while let Some(arg) = it.next() {
        match handle_config_opt(|v| file = PathBuf::from(v), help, hint, &arg, &mut it) {
            ConfigTok::Exit(code) => return Err(code),
            ConfigTok::Option => continue,
            ConfigTok::Positional => positionals.push(arg),
        }
    }
    Ok((file, positionals))
}

/// How a shared config argument is classified while parsing `get`/`set`.
#[derive(Debug, Clone, Copy)]
enum ConfigTok {
    /// This option should end the command now (`--help`) or is an error.
    Exit(ExitCode),
    /// The argument was a `-c/--config` flag and must not become a positional.
    Option,
    /// The argument is a positional the caller should handle.
    Positional,
}

/// Classifies one shared config option (`-c/--config`, `--help`) from a
/// collected argument iterator, consuming a `--config` value when present.
fn handle_config_opt(
    mut on_file: impl FnMut(String),
    help: &str,
    hint: &str,
    arg: &str,
    it: &mut impl Iterator<Item = String>,
) -> ConfigTok {
    match arg {
        "-c" | "--config" => match it.next() {
            Some(v) => {
                on_file(v);
                ConfigTok::Option
            }
            None => {
                eprintln!("missing value for {arg}{hint}");
                ConfigTok::Exit(ExitCode::from(2))
            }
        },
        "--help" | "-h" => {
            println!("{help}");
            ConfigTok::Exit(ExitCode::SUCCESS)
        }
        other if other.starts_with('-') => {
            eprintln!("unknown option: {other}{hint}");
            ConfigTok::Exit(ExitCode::from(2))
        }
        _ => ConfigTok::Positional,
    }
}

/// `carma config set <path> <value> [--config <file>]`: writes `<value>` at
/// dot+index `path`, persisting the change. The value is parsed as JSON when
/// it parses; otherwise the raw text is written as a string, so a plain id
/// needs no quotes (a string with spaces still uses JSON quoting, `"…"`).
/// After a successful write, and when a daemon is running, the CLI also sends
/// a `config <path>` notify over the control socket (the client is dumb: it
/// always sends the written key path verbatim). Reaching no daemon is not an
/// error — the file was still written, so the set succeeds either way.
fn config_set(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma config set --help' for usage";
    let (file, positionals) = match split_config_args(args, CONFIG_SET_HELP, HINT) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut positionals = positionals.into_iter();
    let path = positionals.next();
    let value = positionals.next();
    if let Some(extra) = positionals.next() {
        eprintln!("unexpected extra argument: {extra}{HINT}");
        return ExitCode::from(2);
    }
    let Some(path) = path else {
        eprintln!("missing path for config set{HINT}");
        return ExitCode::from(2);
    };
    let Some(value) = value else {
        eprintln!("missing value for config set{HINT}");
        return ExitCode::from(2);
    };

    match config::set_value(&file, &path, &value) {
        Ok(()) => {
            let _ = send_config_notify(&file, &path);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("failed to write config: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Sends a `config <key>` notify to the daemon over the project's control
/// socket, or does nothing when no daemon is reachable. The file write is the
/// source of truth and has already happened; the notify is best-effort, so a
/// missing daemon is never an error.
fn send_config_notify(config_path: &std::path::Path, key: &str) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let socket = match daemon::socket_path(config_path) {
        Ok(p) => p,
        Err(_) => return Ok(()),
    };
    let mut stream = match UnixStream::connect(&socket) {
        Ok(s) => s,
        // No daemon running: nothing to notify, and that is fine.
        Err(_) => return Ok(()),
    };
    // The file write has already happened; the notify must never block the
    // caller. A daemon that connects but stops responding would otherwise hang
    // `config set` forever, so bound the round-trip short.
    let short = std::time::Duration::from_millis(500);
    if stream.set_read_timeout(Some(short)).is_err()
        || stream.set_write_timeout(Some(short)).is_err()
    {
        return Err("set socket timeout".to_string());
    }
    let mut r = request("config");
    set_key(&mut r, key.to_string());
    let request = protocol::Envelope::new(r);
    let line = match serde_json::to_string(&request) {
        Ok(l) => l,
        Err(e) => return Err(format!("encode request: {e}")),
    };
    if writeln!(stream, "{line}").is_err() {
        return Err("write request".to_string());
    }
    // Read and discard the response line so the daemon's writer lock is not
    // held; a peer that stops reading would otherwise fill its buffer and the
    // daemon would drop the connection. The outcome we care about (the file
    // was written) has already happened.
    let mut out = String::new();
    if BufReader::new(stream).read_line(&mut out).is_err() {
        return Err("read response".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod port_resolution_tests {
    use super::*;

    fn device(
        key: &str,
        name: &str,
        description: &str,
        direction: audio_io::Direction,
        kind: audio_io::DeviceKind,
    ) -> audio_io::Device {
        audio_io::Device {
            id: 1,
            name: name.into(),
            key: key.into(),
            description: description.into(),
            direction,
            kind,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        }
    }

    #[test]
    fn selector_resolves_distinct_node_name_separately_from_key() {
        let devices = vec![device(
            "usb-input-key",
            "alsa_input.usb-node",
            "Scarlett Solo USB",
            audio_io::Direction::Input,
            audio_io::DeviceKind::Hardware,
        )];
        let by_key =
            resolve_port_device(&devices, config::BindingDirection::Input, "usb-input-key")
                .expect("key must resolve");
        let by_name = resolve_port_device(
            &devices,
            config::BindingDirection::Input,
            "alsa_input.usb-node",
        )
        .expect("node name must resolve");
        assert_eq!(by_key.key, "usb-input-key");
        assert_eq!(by_name.key, "usb-input-key");
    }

    #[test]
    fn ambiguous_selector_errors_listing_matching_candidates() {
        let devices = vec![
            device(
                "key-a",
                "node-a",
                "Shared Name",
                audio_io::Direction::Input,
                audio_io::DeviceKind::Hardware,
            ),
            device(
                "key-b",
                "node-b",
                "Shared Name",
                audio_io::Direction::Input,
                audio_io::DeviceKind::Hardware,
            ),
        ];
        let err = resolve_port_device(&devices, config::BindingDirection::Input, "Shared Name")
            .unwrap_err();
        assert!(err.contains("multiple"), "{err}");
        assert!(err.contains("key-a (Shared Name)"), "{err}");
        assert!(err.contains("key-b (Shared Name)"), "{err}");
    }

    #[test]
    fn no_match_lists_every_live_hardware_candidate_of_the_direction() {
        let devices = vec![
            device(
                "in-key",
                "in-node",
                "Input One",
                audio_io::Direction::Input,
                audio_io::DeviceKind::Hardware,
            ),
            device(
                "mon-key",
                "out.monitor",
                "system: Out (monitor)",
                audio_io::Direction::Input,
                audio_io::DeviceKind::Monitor,
            ),
        ];
        let err =
            resolve_port_device(&devices, config::BindingDirection::Input, "mon-key").unwrap_err();
        assert!(err.contains("monitor devices cannot be bound"), "{err}");
        let err =
            resolve_port_device(&devices, config::BindingDirection::Input, "nope").unwrap_err();
        assert!(err.contains("in-key (Input One)"), "{err}");
        assert!(
            !err.contains("mon-key"),
            "monitor listed as candidate: {err}"
        );
    }
}
