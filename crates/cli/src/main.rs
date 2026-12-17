//! `carma` command-line front end. Parses `devices`, `create`, `config` and
//! `record` (which runs inside a project), drives the engine facade and prints
//! the result. It never reaches into clock, audio-io or recorder directly.

use std::path::PathBuf;
use std::process::ExitCode;

use engine::CarmaEngine;
use interfaces::{Engine, SAMPLE_RATE};

mod vkey;

const USAGE: &str = "\
carma — modular audio recorder

USAGE:
    carma devices                              list input/output devices as JSON
    carma create <path> <name>                 scaffold a new project
    carma create midi-track [-c <project.json>] [--output <bus_id>]
                                               append an empty midi track (wired to the
                                               named bus, or the first one) to the project
    carma create audio-track [--source <source_id>] [--output <bus_id>] [-c <project.json>]
                                               append an audio track (wired to the named
                                               bus, or the first one); --source scaffolds
                                               one playable clip at position 0 referencing
                                               the source, so a just-recorded take plays
    carma record [-p <input_port_id>] [-o <out.wav>] [-c <project.json>]
                                               record a take inside a project until Ctrl-C
    carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]
                                               play the click to metronome.output.port until Ctrl-C
    carma config get [--config <file>] [<path>]  read a project JSON value
    carma config set <path> <value> [--config <file>]  write a value (JSON, or a bare string)
    carma import <file>... [-c <project.json>] convert audio files into media/ as 48 kHz 24-bit
                                               WAV and register them as sources
    carma daemon [-c <project.json>]           run the daemon until SIGINT/SIGTERM
    carma synth [-c <project.json>]            run the instrument process (foreground; Ctrl-C
                                               stops it, `&` backgrounds it); it binds the midi
                                               socket transport and renders notes to audio
    carma vkey [-c <project.json>]             raw-key terminal client: map keys to notes
                                               (octave shift, velocity, gate = key hold); sends
                                               note on/off only while a midi take records
    carma status [-c <project.json>]           print the daemon's status snapshot
    carma send record [--input-port <input_port_id>] [--track <track_id>] [-c <project.json>]
                                               start a take on the daemon; --track on a midi
                                               track starts a notes-only take (no input port,
                                               no WAV) whose pushed notes merge into that
                                               track at stop; --track on an audio track records
                                               the normal audio take and appends its WAV as a
                                               clip on that track at the take-start position
    carma send note <on|off> <pitch> [<velocity>] [-c <project.json>]
                                               push one note into the running notes-only take
                                               (on requires a velocity 0-127; off closes the
                                               pending note, its gate is echoed; refused while
                                               idle, playing or recording an audio take)
    carma send autom <target> <value> [-c <project.json>]
                                               feed a live automation value to a playback
                                               session (applied live at the next quantum;
                                               discarded unless the play was armed; refused
                                               while a take is recording)
    carma send play [--arm-automation] [-c <project.json>]
                                               play the project's clips to their resolved output
                                               until stop (resumes a paused playback session);
                                               --arm-automation merges performed automation into
                                               the document when the session stops
    carma send pause [-c <project.json>]       pause the running playback session (play resumes it)
    carma send move <pos> [-c <project.json>]  set the transport position (idle: next play starts there;
                                               playing: jump the live session there). <pos> is an absolute
                                               frame or bar.beat[.subdiv]
    carma send stop [-c <project.json>]        end the current take or playback session
    carma send status [-c <project.json>]      print the daemon's status snapshot
    carma send reload [-c <project.json>]      force the daemon to re-read project.json

OPTIONS:
    -p, --port, --input-port <input_port_id>
                               input port to capture from (default: first ports.inputs; the
                               explicit --input-port name is preferred on `send record`)
    -o, --output <out.wav>      output file (default: <project>/media/take_<timestamp>.wav)
    --bpm <bpm>                 metronome tempo override (default: tempo[0].bpm)
    --bars <bars>               stop after this many whole bars (default: until Ctrl-C)
    -c, --config <file>         project file to read/write (default: project.json)
";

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

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };

    match cmd.as_str() {
        "devices" => devices(),
        "create" => create(args),
        "record" => record(args),
        "metronome" => metronome(args),
        "config" => config(args),
        "import" => import_audio(args),
        "daemon" => daemon(args),
        "synth" => synth(args),
        "vkey" => vkey(args),
        "status" => status(args),
        "send" => send(args),
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// `carma synth [-c <project.json>]`: the VST-instrument process. Binds the
/// midi socket transport (the daemon's listener) and answers render windows:
/// frame-stamped note data in, rendered stereo audio out, using the same
/// voice core as the in-process instrument. Runs foreground like `carma
/// daemon`; Ctrl-C stops it.
fn synth(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let socket = match audio_io::midi_socket_path(&config_path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("synth failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    match synth::serve(&socket) {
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
fn vkey(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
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

    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    if crossterm::terminal::enable_raw_mode().is_err() {
        eprintln!("vkey needs a terminal");
        return ExitCode::FAILURE;
    }
    let mut stdout = std::io::stdout();
    use std::io::Write;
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
        let kind = match key.kind {
            KeyEventKind::Press => vkey::KeyKind::Press,
            KeyEventKind::Release => vkey::KeyKind::Release,
            // Auto-repeat of a held key must not retrigger the note.
            _ => continue,
        };
        let events = vkey.lock().unwrap().on_key(ch, kind);
        for event in events {
            match event {
                vkey::VkeyEvent::Echo(text) => {
                    println!("{text}");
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
    let mut config_path = PathBuf::from("project.json");
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => files.push(PathBuf::from(other)),
        }
    }
    if files.is_empty() {
        eprintln!("import needs at least one file\n\n{USAGE}");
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

/// `carma daemon [-c <project.json>]`: runs the long-lived daemon in the
/// foreground, binding the control socket and serving JSONL requests until
/// SIGINT/SIGTERM. Fail-fast on a bad project file and on a second daemon
/// already holding the project's socket.
fn daemon(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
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
/// a take (first input port, default `media/` destination), `play` starts a
/// clip-playback session (or resumes a paused one), `pause` freezes the
/// running playback session, `stop` ends whatever is active; all fail fast
/// without a daemon or on an `err` response.
fn send(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(cmd) = args.next() else {
        eprintln!("missing command for send\n\n{USAGE}");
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
        other => {
            eprintln!("unknown send command: {other}\n\n{USAGE}");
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
/// an explicit `--input-port <id>` (synonymous with `-p/--port`) input port to
/// capture, and `--track <id>` to record into a track: a midi target starts
/// the notes-only take (which refuses an input port — the daemon enforces
/// that), an audio target records the normal audio take and appends its clip
/// to that track at stop (its input port applies like any audio take). Prints
/// the response's `result` on success. Options may appear in any order; other
/// options and stray positionals are usage errors. The daemon itself refuses
/// an unknown port or track before anything starts.
fn send_record(mut args: impl Iterator<Item = String>) -> ExitCode {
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
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}\n\n{USAGE}");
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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let on = match positionals.first().map(String::as_str) {
        Some("on") => true,
        Some("off") => false,
        _ => {
            eprintln!("note requires on|off\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let pitch: u64 = match positionals.get(1) {
        Some(p) => match p.parse() {
            Ok(v) if v <= 127 => v,
            _ => {
                eprintln!("note pitch must be 0-127\n\n{USAGE}");
                return ExitCode::from(2);
            }
        },
        None => {
            eprintln!("note requires a pitch\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let velocity: Option<u64> = match positionals.get(2) {
        Some(v) => match v.parse() {
            Ok(n) if n <= 127 => Some(n),
            _ => {
                eprintln!("note velocity must be 0-127\n\n{USAGE}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if on && velocity.is_none() {
        eprintln!("note on requires a velocity\n\n{USAGE}");
        return ExitCode::from(2);
    }
    if let Some(extra) = positionals.get(3) {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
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
    let mut file = PathBuf::from("project.json");
    let mut arm = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--arm-automation" => arm = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}\n\n{USAGE}");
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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() != 1 {
        eprintln!("move requires exactly one position (e.g. `3.2` or `100000`)\n\n{USAGE}");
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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() != 2 {
        eprintln!("autom requires a target (tracks|buses.<id>.<gain|pan>) and a value\n\n{USAGE}");
        return ExitCode::from(2);
    }
    let value: f64 = match positionals[1].parse() {
        Ok(v) => v,
        Err(_) => {
            eprintln!(
                "autom value must be a number, got {}\n\n{USAGE}",
                positionals[1]
            );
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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if let Some(extra) = positionals.first() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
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
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    let socket = daemon::socket_path(config_path).map_err(|e| e.to_string())?;
    let mut stream = UnixStream::connect(&socket)
        .map_err(|_| format!("no carma daemon on {}", socket.display()))?;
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
        protocol::Message::Ok { id: rid, result } if rid == id => Ok(result),
        protocol::Message::Err { error, .. } => Err(error),
        _ => Err("daemon sent an unexpected response".to_string()),
    }
}

/// Prints the input/output device surface as one JSON array, e.g.
/// `[{"name":"Headphones","direction":"output","hardware_channels":[1,2]}]`.
fn devices() -> ExitCode {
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

/// `carma create <path> <name>`: scaffolds `<path>/<slug>/project.json` and
/// prints the created file's path. `carma create midi-track` and `carma
/// create audio-track` route to the track authoring commands instead (append
/// a track to a project).
fn create(mut args: impl Iterator<Item = String>) -> ExitCode {
    let first = args.next();
    if first.as_deref() == Some("midi-track") {
        return create_midi_track(args);
    }
    if first.as_deref() == Some("audio-track") {
        return create_audio_track(args);
    }
    let base = match first {
        Some(v) => PathBuf::from(v),
        None => {
            eprintln!("missing project path for create\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let name = match args.next() {
        Some(v) => v,
        None => {
            eprintln!("missing project name for create\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Some(extra) = args.next() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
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
    let mut file = PathBuf::from("project.json");
    let mut output: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--output" | "-o" => match args.next() {
                Some(v) => output = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}\n\n{USAGE}");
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
    let mut file = PathBuf::from("project.json");
    let mut output: Option<String> = None;
    let mut source: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--source" => match args.next() {
                Some(v) => source = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--output" | "-o" => match args.next() {
                Some(v) => output = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other => {
                eprintln!("unexpected extra argument: {other}\n\n{USAGE}");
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
    let mut port: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--port" | "--input-port" => match args.next() {
                Some(v) => port = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-o" | "--output" | "--out" => match args.next() {
                Some(v) => out = Some(PathBuf::from(v)),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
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
    let mut config_path = PathBuf::from("project.json");
    let mut bpm: Option<f64> = None;
    let mut bars: Option<u64> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--bpm" => match args.next() {
                Some(v) => match v.parse::<f64>() {
                    Ok(n) if n > 0.0 => bpm = Some(n),
                    _ => {
                        eprintln!("invalid --bpm value: {v}\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--bars" => match args.next() {
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if n >= 1 => bars = Some(n),
                    _ => {
                        eprintln!("invalid --bars value: {v}\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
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
        eprintln!("missing config subcommand (get|set)\n\n{USAGE}");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "get" => config_get(args),
        "set" => config_set(args),
        other => {
            eprintln!("unknown config subcommand: {other}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn config_get(args: impl Iterator<Item = String>) -> ExitCode {
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() > 1 {
        eprintln!("unexpected extra argument: {}\n\n{USAGE}", positionals[1]);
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
) -> Result<(PathBuf, Vec<String>), ExitCode> {
    let mut file = PathBuf::from("project.json");
    let mut positionals = Vec::new();
    let mut items: Vec<String> = args.collect();
    let mut it = items.drain(..);
    while let Some(arg) = it.next() {
        match handle_config_opt(|v| file = PathBuf::from(v), &arg, &mut it) {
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
                eprintln!("missing value for {arg}\n\n{USAGE}");
                ConfigTok::Exit(ExitCode::from(2))
            }
        },
        "--help" | "-h" => {
            println!("{USAGE}");
            ConfigTok::Exit(ExitCode::SUCCESS)
        }
        other if other.starts_with('-') => {
            eprintln!("unknown option: {other}\n\n{USAGE}");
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
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut positionals = positionals.into_iter();
    let path = positionals.next();
    let value = positionals.next();
    if let Some(extra) = positionals.next() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
        return ExitCode::from(2);
    }
    let Some(path) = path else {
        eprintln!("missing path for config set\n\n{USAGE}");
        return ExitCode::from(2);
    };
    let Some(value) = value else {
        eprintln!("missing value for config set\n\n{USAGE}");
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
