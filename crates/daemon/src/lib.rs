//! The carma daemon: a long-lived process speaking the JSONL `protocol` over
//! a Unix socket. It owns the engine and the project context: `record` plans
//! and starts a take (`plan_record` semantics, the requested input port or
//! the first one), `play` plans and starts a clip-playback session, `stop`
//! ends whichever is active, and `status` reports the idle/recording/playing
//! snapshot with the
//! growing session position. Connections that opt in with a `subscribe`
//! request receive `state`, `position` (throttled 10-30 Hz) and `error`
//! events while a session runs; async failures (e.g. disk full mid-take)
//! surface as an `error` event and return the daemon to idle.

#![forbid(unsafe_code)]

mod socket;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use engine::CarmaEngine;
use interfaces::{Engine, MeterChange, Recorder, RecorderError, TempoChange};
use protocol::{Envelope, LiveEffect, Message, VERSION};
use serde_json::{json, Value};

/// Builds the recorder backing one take; injectable (mirroring the engine's
/// seam) so a disk-full take is reproducible headless in daemon-level tests.
/// `None` uses the engine's default WAV recorder.
pub type ServerRecorderFactory =
    Arc<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send + Sync>;

pub use socket::socket_path;

/// Errors while starting or running the daemon.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("not a project: {0}")]
    NotAProject(String),
    #[error("daemon already running on {0}")]
    AlreadyRunning(String),
    #[error("daemon io error: {0}")]
    Io(String),
    #[error("cannot derive a socket slug from {0}")]
    NoSlug(String),
    #[error("cannot install signal handler: {0}")]
    Signal(String),
    #[error("config error: {0}")]
    Configure(String),
}

/// The long-lived daemon: a bound control socket plus the quit flag the
/// signal handler flips. The project context and the current take (at most one
/// engine) live in daemon memory, shared with every control connection.
pub struct Daemon {
    listener: UnixListener,
    socket_path: PathBuf,
    quit: Arc<AtomicBool>,
    shared: Arc<ServerState>,
}

/// State shared by the accept loop and every control-connection thread: the
/// project path the daemon validates at start, the single take slot
/// (`record` refuses while it is occupied, `stop` empties it), the event
/// subscriber registry (each connection registers on connect and is dropped
/// on disconnect), the injectable recorder factory, and the capture-surface
/// mode resolved once from the environment at start.
struct ServerState {
    config_path: PathBuf,
    take: Mutex<Option<ActiveSession>>,
    subscribers: Mutex<Vec<Subscriber>>,
    next_sub: AtomicU64,
    /// True when every device resolves against the fake surface
    /// (`CARMA_CAPTURE=fake`), so record/play run without a PipeWire daemon.
    /// Resolved once at daemon start; never re-read per request.
    fake_mode: bool,
    recorder_factory: Option<ServerRecorderFactory>,
}

/// One control connection opted into the event stream: the event names it
/// subscribed to (an empty list means it receives no events) and the shared
/// writer handle used for both responses and broadcasts.
struct Subscriber {
    id: u64,
    events: Vec<String>,
    writer: Arc<Mutex<UnixStream>>,
}

/// The daemon's one active session: a recording take (an engine capturing to
/// an output path) or a playback session (an engine rendering clip lines to
/// its sink). The single slot makes `record` and `play` mutually exclusive;
/// `stop` ends whichever is active.
struct ActiveSession {
    engine: CarmaEngine,
    kind: TakeKind,
}

/// Which session occupies the daemon's single slot.
enum TakeKind {
    /// A take capturing input to `out_path`.
    Recording { out_path: PathBuf },
    /// A `send play` session rendering the project's clip lines.
    Playing,
}

impl Daemon {
    /// Validates the project context (same fail-fast "not a project" as
    /// `record`) and binds the control socket. A second daemon on the same
    /// project is refused while the first is alive; a socket nobody holds is
    /// stale and rebound. The socket file is owner-only (mode 0600).
    pub fn start(config: &Path) -> Result<Self, DaemonError> {
        Self::start_with_recorder_factory(config, None)
    }

    /// Starts the daemon with an injectable recorder factory (mirroring the
    /// engine's seam), so a disk-full take is reproducible headless in
    /// daemon-level tests instead of filling a real disk.
    pub fn start_with_recorder_factory(
        config: &Path,
        recorder_factory: Option<ServerRecorderFactory>,
    ) -> Result<Self, DaemonError> {
        config::FileConfig::open(config).map_err(|e| DaemonError::NotAProject(e.to_string()))?;
        let socket_path = socket_path(config)?;
        if let Some(dir) = socket_path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| DaemonError::Io(format!("create {}: {e}", dir.display())))?;
        }
        if socket_path.exists() {
            match UnixStream::connect(&socket_path) {
                Ok(_) => {
                    return Err(DaemonError::AlreadyRunning(
                        socket_path.display().to_string(),
                    ));
                }
                Err(_) => {
                    std::fs::remove_file(&socket_path)
                        .map_err(|e| DaemonError::Io(format!("remove stale socket: {e}")))?;
                }
            }
        }
        let listener = match UnixListener::bind(&socket_path) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                return Err(DaemonError::AlreadyRunning(
                    socket_path.display().to_string(),
                ));
            }
            Err(e) => {
                return Err(DaemonError::Io(format!(
                    "bind {}: {e}",
                    socket_path.display()
                )));
            }
        };
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| DaemonError::Io(format!("chmod socket: {e}")))?;
        let quit = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&quit);
        // Installed once, at daemon start: from here on a SIGINT/SIGTERM ends
        // not just the accept loop but also any active take, so the WAV is
        // finalized before the daemon exits.
        ctrlc::set_handler(move || flag.store(true, Ordering::Release))
            .map_err(|e| DaemonError::Signal(e.to_string()))?;
        // One decision point for the capture surface: `CARMA_CAPTURE=fake`
        // stands every device in for headless tests. Resolved here (a bad
        // value fails fast at startup) and threaded into the planners, so the
        // request handlers never touch the environment.
        let fake_mode = match std::env::var("CARMA_CAPTURE") {
            Ok(v) if v == "fake" => true,
            Err(_) => false,
            Ok(other) => {
                return Err(DaemonError::Configure(format!(
                    "unknown CARMA_CAPTURE value: {other}"
                )));
            }
        };
        let shared = Arc::new(ServerState {
            config_path: config.to_path_buf(),
            take: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
            next_sub: AtomicU64::new(0),
            fake_mode,
            recorder_factory,
        });
        Ok(Self {
            listener,
            socket_path,
            quit,
            shared,
        })
    }

    /// Serves the control socket until SIGINT/SIGTERM flips the quit flag,
    /// then removes the socket file so a later start rebinds cleanly. Each
    /// connection is handled on its own thread, capped at `MAX_CONNECTIONS`;
    /// the accept loop stays non-blocking so a signal ends the loop promptly.
    pub fn run(&mut self) -> Result<(), DaemonError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|e| DaemonError::Io(format!("nonblocking: {e}")))?;
        let active = Arc::new(AtomicUsize::new(0));
        let mut last_sample = Instant::now();
        loop {
            if self.quit.load(Ordering::Acquire) {
                break;
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // Refuse once the cap is reached: close the connection
                    // instead of spawning an unbounded number of threads.
                    if active.load(Ordering::Acquire) >= MAX_CONNECTIONS {
                        drop(stream);
                        continue;
                    }
                    active.fetch_add(1, Ordering::AcqRel);
                    let acting = Arc::clone(&active);
                    let shared = Arc::clone(&self.shared);
                    std::thread::spawn(move || {
                        handle_conn(stream, shared);
                        acting.fetch_sub(1, Ordering::Release);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(DaemonError::Io(format!("accept: {e}"))),
            }
            // Sample the active take's session position and surface async
            // failures at ~20 Hz (inside the 10-30 Hz contract), independent of
            // connection activity: the WouldBlock sleep paces an idle daemon,
            // the throttle paces one that keeps accepting connections.
            if last_sample.elapsed() >= Duration::from_millis(50) {
                sample_take(&self.shared);
                last_sample = Instant::now();
            }
        }
        // A session still running when the signal arrived must be finalized:
        // a take's WAV must be left valid, not truncated mid-write; a
        // playback worker must be stopped so the daemon can exit.
        if let Some(active) = self.shared.take.lock().unwrap().take() {
            let mut engine = active.engine;
            match active.kind {
                TakeKind::Recording { .. } => {
                    let _ = engine.stop();
                }
                TakeKind::Playing => engine.stop_playback(),
            }
            broadcast(
                &self.shared,
                &Message::State {
                    state: "idle".into(),
                },
            );
        }
        let _ = std::fs::remove_file(&self.socket_path);
        Ok(())
    }
}

/// Hard cap on concurrent control connections and on one request line. The
/// daemon is a local control plane, but the caps keep a misbehaving client
/// from exhausting threads or growing the daemon's memory with a single
/// never-terminating line.
const MAX_CONNECTIONS: usize = 64;
const MAX_LINE: usize = 64 * 1024;

/// One line read from a control connection.
enum Line {
    /// The complete line's payload (the trailing newline stripped).
    Data(Vec<u8>),
    /// End of input with no byte read.
    Eof,
    /// A nonblocking connection had no bytes waiting; poll again later.
    Idle,
    /// The line exceeded `MAX_LINE` bytes without a newline.
    TooLong,
}

/// Reads the next `\n`-terminated line into `pending`, so a client sending
/// an unending line cannot grow the daemon's memory without bound. `pending`
/// carries any partial line across calls: a nonblocking connection with no
/// bytes waiting returns `Idle` without losing the bytes already read, so a
/// client that sends half a line then pauses is not disconnected.
fn read_line<R: BufRead>(reader: &mut R, pending: &mut Vec<u8>) -> std::io::Result<Line> {
    loop {
        let buf = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(Line::Idle),
            Err(e) => return Err(e),
        };
        if buf.is_empty() {
            return Ok(if pending.is_empty() {
                Line::Eof
            } else {
                Line::Data(std::mem::take(pending))
            });
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if pending.len() + pos > MAX_LINE {
                reader.consume(pos + 1);
                pending.clear();
                return Ok(Line::TooLong);
            }
            pending.extend_from_slice(&buf[..pos]);
            reader.consume(pos + 1);
            return Ok(Line::Data(std::mem::take(pending)));
        }
        let n = buf.len();
        if pending.len() + n > MAX_LINE {
            reader.consume(n);
            pending.clear();
            return Ok(Line::TooLong);
        }
        pending.extend_from_slice(buf);
        reader.consume(n);
    }
}

/// Writes one JSONL response, retrying briefly while the peer's socket
/// buffer is full so a slow-but-alive reader still gets its reply; a peer
/// that stays full longer is dropped by the caller. Responses are written
/// under the connection's writer lock, so they can never interleave with
/// broadcasts.
fn write_response(writer: &mut UnixStream, text: &str) -> std::io::Result<()> {
    for _ in 0..5 {
        match writeln!(writer, "{text}").and_then(|_| writer.flush()) {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            other => return other,
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "peer not reading responses",
    ))
}

/// Serves one connection: reads one JSONL envelope per line, answers each
/// request on the same stream (writes go through the same handle broadcasts
/// use, so responses and events never interleave), and stops when the client
/// goes away. A line that is not a valid envelope gets an `err` without an id
/// (there is none to echo), and the connection stays open. A line under the
/// wrong protocol version gets an `err` echoing the request's id when it has
/// one. Every connection registers as a subscriber on connect (event list
/// empty until a `subscribe` request sets it) and is deregistered on exit.
fn handle_conn(stream: UnixStream, shared: Arc<ServerState>) {
    // The connection is polled, not blocked on: a broadcast must never wait
    // on a subscriber that stopped reading, so a full socket buffer is a
    // subscription-drop condition for that client rather than a daemon-wide
    // stall. Reads and writes share this nonblocking socket; responses to a
    // slow peer are retried briefly, events broadcast to a full buffer are
    // dropped with the subscription.
    let _ = stream.set_nonblocking(true);
    let writer = Arc::new(Mutex::new(stream));
    let mut reader = BufReader::new(writer.lock().unwrap().try_clone().expect("clone stream"));
    let id = shared.next_sub.fetch_add(1, Ordering::Relaxed);
    shared.subscribers.lock().unwrap().push(Subscriber {
        id,
        events: Vec::new(),
        writer: Arc::clone(&writer),
    });
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let line = match read_line(&mut reader, &mut pending) {
            Ok(Line::Idle) => {
                // No request bytes waiting; back off so an idle connection
                // does not spin the CPU.
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong) => {
                if let Ok(text) = serde_json::to_string(&Envelope::new(Message::Err {
                    id: None,
                    error: "request line too long".into(),
                })) {
                    let mut w = writer.lock().unwrap();
                    let _ = write_response(&mut w, &text);
                }
                break;
            }
            Ok(Line::Data(payload)) => String::from_utf8_lossy(&payload).into_owned(),
        };
        let response = match serde_json::from_str::<Envelope>(&line) {
            Ok(env) => respond_envelope(env, &shared, Some(id)),
            Err(_) => Envelope::new(Message::Err {
                id: None,
                error: "invalid request".into(),
            }),
        };
        if let Ok(text) = serde_json::to_string(&response) {
            let mut w = writer.lock().unwrap();
            if write_response(&mut w, &text).is_err() {
                // A peer that cannot take a response (buffer full for too
                // long, or gone) cannot be served; drop the connection.
                break;
            }
        }
    }
    shared.subscribers.lock().unwrap().retain(|s| s.id != id);
}

/// Checks the wire version, then maps the request to its response. A message
/// under a version the daemon does not speak is refused with an `err`, echoing
/// the request's id when the message carries one.
fn respond_envelope(env: Envelope, shared: &ServerState, sub: Option<u64>) -> Envelope {
    if env.v != VERSION {
        return Envelope::new(Message::Err {
            id: message_id(&env.message),
            error: format!("unsupported protocol version: {}", env.v),
        });
    }
    respond(env.message, shared, sub)
}

/// Extracts a well-formed message's `id`, if it has one, so a version-mismatch
/// error can echo it.
fn message_id(msg: &Message) -> Option<String> {
    match msg {
        Message::Request { id, .. } | Message::Ok { id, .. } => Some(id.clone()),
        Message::Err { id, .. } => id.clone(),
        _ => None,
    }
}

/// Maps one request message to one response: `status` answers with the current
/// snapshot, `subscribe` sets the connection's event filter, `record` plans
/// and starts a take (broadcasting the recording transition), `stop`
/// finalizes the active take (broadcasting idle, or error + idle when the
/// take died on a write failure), `config` feeds a live-document notify
/// (broadcasting its applied/staged outcome), `reload` forces a full re-read
/// of the document (broadcasting its ack), unknown commands get an `err`
/// echoing the request's id, and any non-request message is an `err` without
/// an id.
fn respond(msg: Message, shared: &ServerState, sub: Option<u64>) -> Envelope {
    match msg {
        Message::Request {
            id,
            cmd,
            events,
            port,
            key,
        } => match cmd.as_str() {
            "status" => Envelope::new(Message::Ok {
                id,
                result: status_snapshot(shared),
            }),
            "config" => config_notify(shared, id, key),
            "reload" => reload_document(shared, id),
            "subscribe" => subscribe(shared, sub, id, events),
            "record" => match session_record(shared, port) {
                Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "recording".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "play" => match session_play(shared) {
                Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "playing".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "stop" => match session_stop(shared) {
                StopResult::Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "idle".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                StopResult::Failed {
                    error,
                    write_failure,
                } => {
                    // The slot was emptied, so the daemon is idle now and
                    // subscribers must not stay stuck on "recording": a take
                    // that had already died on an async write error also gets
                    // the `error` event before the idle transition.
                    if write_failure {
                        broadcast(
                            shared,
                            &Message::Error {
                                error: error.clone(),
                            },
                        );
                    }
                    broadcast(
                        shared,
                        &Message::State {
                            state: "idle".into(),
                        },
                    );
                    Envelope::new(Message::Err {
                        id: Some(id),
                        error,
                    })
                }
                StopResult::NotActive => Envelope::new(Message::Err {
                    id: Some(id),
                    error: "not recording or playing".into(),
                }),
            },
            other => Envelope::new(Message::Err {
                id: Some(id),
                error: format!("unknown command: {other}"),
            }),
        },
        _ => Envelope::new(Message::Err {
            id: None,
            error: "invalid request".into(),
        }),
    }
}

/// Sets a connection's event filter from a `subscribe` request: validates the
/// event names against the protocol's declared types (state, position, error
/// and the reserved hotplug) and echoes the accepted list. An unknown name or
/// an empty/absent list is refused; the connection stays subscribed to
/// whatever had been set before.
fn subscribe(
    shared: &ServerState,
    sub: Option<u64>,
    id: String,
    events: Option<Vec<String>>,
) -> Envelope {
    let Some(sub) = sub else {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "subscribe outside a connection".into(),
        });
    };
    let events = events.unwrap_or_default();
    const KNOWN: &[&str] = &["state", "position", "error", "hotplug", "config", "reload"];
    if events.is_empty() {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "subscribe requires at least one event".into(),
        });
    }
    if let Some(bad) = events.iter().find(|e| !KNOWN.contains(&e.as_str())) {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: format!("unknown event: {bad}"),
        });
    }
    let mut subs = shared.subscribers.lock().unwrap();
    if let Some(s) = subs.iter_mut().find(|s| s.id == sub) {
        s.events = events.clone();
    }
    Envelope::new(Message::Ok {
        id,
        result: json!({ "events": events }),
    })
}

/// The set of document top-level segments the daemon treats as live-eligible
/// from a `config` notify. The client is dumb (it always sends the written
/// key); the daemon owns this whitelist. Prefix-matching the key's first
/// segment keeps each top-level member on one bucket (tempo/meter, tracks /
/// loops, output route) without redefining membership per key.
fn whitelisted(key: &str) -> bool {
    let head = key.split(['.', '[']).next().unwrap_or("");
    matches!(
        head,
        "tempo" | "meter" | "tracks" | "playback" | "buses" | "metronome"
    )
}

/// Whether a notify's key belongs to the tempo/meter axis this ticket applies
/// live (its first top-level segment is `tempo` or `meter`). Other whitelisted
/// keys (tracks/playback/buses/metronome) stay acked but are applied by later
/// tickets or never.
fn is_tempo_meter_key(key: &str) -> bool {
    matches!(key.split(['.', '[']).next(), Some("tempo") | Some("meter"))
}

/// Re-reads the document's full `tempo[]`/`meter[]` maps, in the same lossy
/// way the engine planner reads them (non-numeric entries dropped).
fn document_tempo_meter(
    shared: &ServerState,
) -> Result<(Vec<TempoChange>, Vec<MeterChange>), String> {
    let config = config::FileConfig::open(&shared.config_path)
        .map_err(|e| format!("re-read failed: {e}"))?;
    Ok((config.tempo_map(), config.meter_map()))
}

/// Marshals the document's current tempo/meter maps into the active session's
/// click line at the next quantum boundary (a no-op when no session holds a
/// click line, e.g. idle, a playback session, or a take with the metronome
/// disabled). Reads the maps only when a session is active, so a malformed map
/// fails the live apply without disturbing a stale read; the old grid keeps
/// playing on any error.
fn apply_tempo_meter_from_doc(shared: &ServerState) -> Result<(), String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_none() {
        return Ok(());
    }
    let (tempo, meter) = document_tempo_meter(shared)?;
    if let Some(active) = slot.as_mut() {
        active.engine.apply_tempo_meter(&tempo, &meter)?;
    }
    Ok(())
}

/// Handles a `config` notify: the client wrote the document and tells the
/// daemon which `key` changed. For a whitelisted key the daemon acks it as
/// live-eligible (`Eligible`); a tempo/meter key additionally re-grids the
/// active session's click line at the next quantum boundary (mid-take, or a
/// no-op with no click line), and a notify that cannot be marshalled answers a
/// sync `err`. Anything else is acked `Staged` — written and acknowledged,
/// applied only later. The outcome is broadcast so any client subscribed to
/// `config` can read it. A notify without a key is refused.
fn config_notify(shared: &ServerState, id: String, key: Option<String>) -> Envelope {
    let Some(key) = key else {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "config requires a key".into(),
        });
    };
    let live = whitelisted(&key);
    if live && is_tempo_meter_key(&key) {
        if let Err(error) = apply_tempo_meter_from_doc(shared) {
            return Envelope::new(Message::Err {
                id: Some(id),
                error,
            });
        }
    }
    let effect = if live {
        LiveEffect::Eligible
    } else {
        LiveEffect::Staged
    };
    let bucket = match effect {
        LiveEffect::Eligible => "eligible",
        LiveEffect::Staged => "staged",
    };
    broadcast(
        shared,
        &Message::Config {
            key: key.clone(),
            effect,
        },
    );
    Envelope::new(Message::Ok {
        id,
        result: json!({ "effect": bucket }),
    })
}

/// Handles a `reload` request: forces a full re-read of the document (the
/// manual fallback for hand-edited files), validating that the file is a
/// readable project document, then re-marshalling this ticket's live keys
/// (tempo/meter) into the active session's grid at the next quantum boundary.
/// A failed live apply surfaces as an `error` event while the ack stays `ok`
/// (reload only promises the re-read); the previously playing grid keeps
/// running. Success is broadcast as a `reload` event so clients can observe
/// it. The daemon never writes the document.
fn reload_document(shared: &ServerState, id: String) -> Envelope {
    match config::FileConfig::open(&shared.config_path) {
        Ok(_) => {
            if let Err(error) = apply_tempo_meter_from_doc(shared) {
                broadcast(shared, &Message::Error { error });
            }
            broadcast(shared, &Message::Reload {});
            Envelope::new(Message::Ok {
                id,
                result: json!({ "reloaded": true }),
            })
        }
        Err(e) => Envelope::new(Message::Err {
            id: Some(id),
            error: format!("reload failed: {e}"),
        }),
    }
}

/// Sends one event to every subscriber whose filter contains the event's
/// name; non-subscribers and connections subscribed to other events receive
/// nothing. Events carry no id. Writes go through each connection's shared
/// writer handle, so they can never interleave with that connection's
/// responses.
fn broadcast(shared: &ServerState, message: &Message) {
    let name = match message {
        Message::State { .. } => "state",
        Message::Position { .. } => "position",
        Message::Error { .. } => "error",
        Message::Hotplug => "hotplug",
        Message::Config { .. } => "config",
        Message::Reload { .. } => "reload",
        _ => return,
    };
    let Ok(text) = serde_json::to_string(&Envelope::new(message.clone())) else {
        return;
    };
    let mut subs = shared.subscribers.lock().unwrap();
    // A subscriber must keep up with the live stream: one that stops reading
    // fills its socket buffer, and waiting on it would stall every broadcast
    // (and the supervisor sampling the accept loop paces). A write failure
    // therefore drops it from the stream.
    let mut drop: Vec<u64> = Vec::new();
    for sub in subs.iter() {
        if !sub.events.iter().any(|e| e == name) {
            continue;
        }
        let mut w = sub.writer.lock().unwrap();
        let delivered = writeln!(w, "{text}").and_then(|_| w.flush());
        if delivered.is_err() {
            drop.push(sub.id);
        }
    }
    if !drop.is_empty() {
        subs.retain(|s| !drop.contains(&s.id));
    }
}

/// One supervisor tick, paced at ~20 Hz by the accept loop: while a take is
/// active, broadcasts its session position (count-off pre-roll included) to
/// position subscribers, and on an async write failure (the record worker
/// stopped on its own, e.g. disk full) finalizes the partially written WAV
/// and broadcasts `error` then `state: idle`.
fn sample_take(shared: &ServerState) {
    let error = {
        let slot = shared.take.lock().unwrap();
        match slot.as_ref() {
            Some(active) => active.engine.write_error(),
            None => return,
        }
    };
    if let Some(message) = error {
        // The take ended on its own: finalize it (the partial WAV must stay
        // valid) and report the failure to subscribers before the idle state.
        let engine = shared.take.lock().unwrap().take().map(|t| t.engine);
        if let Some(mut engine) = engine {
            let _ = engine.stop();
            broadcast(shared, &Message::Error { error: message });
            broadcast(
                shared,
                &Message::State {
                    state: "idle".into(),
                },
            );
        }
        return;
    }
    let frames = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .map(|t| t.engine.session_frames());
    if let Some(frames) = frames {
        broadcast(shared, &Message::Position { frames });
    }
}

/// Starts a take: re-opens the project file and plans it exactly like
/// `carma record` (the requested input port or the first `ports.inputs`,
/// default `media/take_<timestamp>.wav`, count-off pre-roll, metronome line
/// and clip lines as configured), swaps in the injectable recorder factory
/// when one
/// was provided, then starts the engine and keeps it as the daemon's current
/// take. Sync planning failures (bad project, unknown or absent input port,
/// unresolved route) surface before anything starts. A second
/// `record` while any session runs is refused: `"already playing"` while a
/// playback session is active, `"already recording"` while a take is.
fn session_record(shared: &ServerState, port: Option<String>) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_some() {
        let playing = matches!(
            slot.as_ref(),
            Some(ActiveSession {
                kind: TakeKind::Playing,
                ..
            })
        );
        return Err(if playing {
            "already playing"
        } else {
            "already recording"
        }
        .into());
    }
    let plan =
        CarmaEngine::plan_record(&shared.config_path, port.as_deref(), None, shared.fake_mode)
            .map_err(|e| e.to_string())?;
    let out_path = plan.out_path.clone();
    let mut engine = plan.engine;
    if let Some(factory) = &shared.recorder_factory {
        let factory = Arc::clone(factory);
        engine.set_recorder_factory(Box::new(move |p| factory(p)));
    }
    if let Err(e) = engine.start(&out_path) {
        return Err(e.to_string());
    }
    *slot = Some(ActiveSession {
        engine,
        kind: TakeKind::Recording {
            out_path: out_path.clone(),
        },
    });
    Ok(json!({ "out": out_path }))
}

/// Starts a playback session: plans the project's clip lines exactly like
/// `carma send play` (output route resolved from the document, fake surface
/// under `CARMA_CAPTURE=fake`) and runs them on the engine's playback
/// worker, kept as the daemon's single active slot. `record` while playing
/// and a second `play` are refused (`"already playing"` / `"already
/// recording"`). Zero lines is a legal silent session. Sync planning
/// failures (bad project, missing source, non-48k source, clip without
/// length, unresolved route) surface before anything starts.
fn session_play(shared: &ServerState) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_some() {
        let playing = matches!(
            slot.as_ref(),
            Some(ActiveSession {
                kind: TakeKind::Playing,
                ..
            })
        );
        return Err(if playing {
            "already playing"
        } else {
            "already recording"
        }
        .into());
    }
    let plan = CarmaEngine::plan_playback(&shared.config_path, shared.fake_mode)
        .map_err(|e| e.to_string())?;
    let line_count = plan.lines.len();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).map_err(|e| e.to_string())?;
    *slot = Some(ActiveSession {
        engine,
        kind: TakeKind::Playing,
    });
    Ok(json!({ "lines": line_count }))
}

/// Outcome of a `stop` request.
enum StopResult {
    /// The session ended cleanly; the written frame count or the playback
    /// position went into `result`.
    Ok(Value),
    /// The session slot was emptied but finalizing it surfaced a failure that
    /// `error` names. `write_failure` says the take had already died on an
    /// async write error (disk full mid-take), which subscribers must hear
    /// as an `error` event before the idle transition.
    Failed { error: String, write_failure: bool },
    /// No session was active; refused without any state change.
    NotActive,
}

/// Ends the active session and reports its position: a take finalizes and
/// reports the written frames, a playback session stops its wall-clock worker
/// and reports where the session clock stopped. Idle daemons
/// refuse with `NotActive`; an engine that stopped on a mid-take write
/// error surfaces it here as `Failed` after finalizing the partial WAV.
fn session_stop(shared: &ServerState) -> StopResult {
    let mut slot = shared.take.lock().unwrap();
    let Some(active) = slot.take() else {
        return StopResult::NotActive;
    };
    let mut engine = active.engine;
    match active.kind {
        TakeKind::Recording { .. } => {
            // `write_error` is only ever set by the record worker when it died
            // on an async write failure, and only cleared by `stop`; check it
            // before finalizing so a failure surfaced here is told apart from a
            // clean stop when the take end is announced to subscribers.
            let write_failure = engine.write_error().is_some();
            match engine.stop() {
                Ok(()) => {
                    let frames = engine.status().written_frames;
                    StopResult::Ok(json!({ "written_frames": frames }))
                }
                Err(e) => StopResult::Failed {
                    error: e.to_string(),
                    write_failure,
                },
            }
        }
        TakeKind::Playing => {
            // Playback ends without a recorder: stop the wall-clock worker and
            // report the final session position.
            engine.stop_playback();
            let position = engine.session_frames();
            StopResult::Ok(json!({ "position": position }))
        }
    }
}

/// The daemon-held state snapshot: `state` is `recording` while a take runs,
/// `playing` while a playback session runs, and `idle` otherwise; `position`
/// is the session clock frame count (count-off
/// pre-roll included, so status shows pre-roll frames like position events
/// do), and `take` carries the destination path of the active take (`null`
/// while idle or playing).
fn status_snapshot(shared: &ServerState) -> Value {
    let slot = shared.take.lock().unwrap();
    match &*slot {
        None => json!({ "state": "idle", "position": 0, "take": null }),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Recording { out_path },
        }) => json!({
            "state": "recording",
            "position": engine.session_frames(),
            "take": { "out": out_path },
        }),
        Some(ActiveSession {
            engine,
            kind: TakeKind::Playing,
        }) => json!({
            "state": "playing",
            "position": engine.session_frames(),
            "take": null,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A fresh daemon state with no take, no subscribers and a placeholder
    /// project path.
    fn idle_state() -> ServerState {
        ServerState {
            config_path: PathBuf::from("project.json"),
            take: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
            next_sub: AtomicU64::new(0),
            fake_mode: false,
            recorder_factory: None,
        }
    }

    /// One end of a socket pair registered as a subscriber with the given
    /// event filter; returns the state and a reader for the other end.
    fn subscriber_state(events: &[&str]) -> (ServerState, UnixStream) {
        let (client, server) = UnixStream::pair().unwrap();
        let state = ServerState {
            config_path: PathBuf::from("project.json"),
            take: Mutex::new(None),
            subscribers: Mutex::new(vec![Subscriber {
                id: 1,
                events: events.iter().map(|s| s.to_string()).collect(),
                writer: Arc::new(Mutex::new(server)),
            }]),
            next_sub: AtomicU64::new(2),
            fake_mode: false,
            recorder_factory: None,
        };
        (state, client)
    }

    /// One end of a socket pair plus a persistent reader over it, so JSONL
    /// lines buffered by an earlier read are never lost.
    fn event_reader(stream: &UnixStream) -> BufReader<UnixStream> {
        let reader = BufReader::new(stream.try_clone().unwrap());
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        reader
    }

    /// Reads one JSONL event (or response) line from `reader` or fails.
    fn read_event(reader: &mut BufReader<UnixStream>) -> serde_json::Value {
        use std::io::BufRead;
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }

    #[test]
    fn status_request_answers_ok_with_the_idle_snapshot() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "status".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Ok { id, result } => {
                assert_eq!(id, "abc");
                assert_eq!(result, json!({"state":"idle","position":0,"take":null}));
            }
            other => panic!("expected ok, got {other:?}"),
        }
    }

    #[test]
    fn unknown_command_answers_err_echoing_the_id() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "xyz".into(),
                cmd: "bogus".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("xyz"));
                assert_eq!(error, "unknown command: bogus");
            }
            other => panic!("expected err, got {other:?}"),
        }
    }

    #[test]
    fn non_request_message_answers_err_without_id() {
        let shared = idle_state();
        let env = respond(
            Message::State {
                state: "idle".into(),
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id, None);
                assert_eq!(error, "invalid request");
            }
            other => panic!("expected err, got {other:?}"),
        }
    }

    #[test]
    fn unsupported_protocol_version_answers_err_echoing_the_id() {
        let shared = idle_state();
        let env = respond_envelope(
            Envelope {
                v: 999,
                message: Message::Request {
                    id: "abc".into(),
                    cmd: "status".into(),
                    events: None,
                    port: None,
                    key: None,
                },
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "unsupported protocol version: 999");
            }
            other => panic!("expected err, got {other:?}"),
        }
    }

    #[test]
    fn stop_with_no_session_answers_not_recording_or_playing() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "stop".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "not recording or playing");
            }
            other => panic!("expected err, got {other:?}"),
        }
    }

    #[test]
    fn record_while_recording_answers_already_recording() {
        let out =
            std::env::temp_dir().join(format!("carma_daemon_take_{}.wav", std::process::id()));
        let mut engine = CarmaEngine::new();
        engine.start(&out).unwrap();
        let shared = ServerState {
            config_path: PathBuf::from("project.json"),
            take: Mutex::new(Some(ActiveSession {
                engine,
                kind: TakeKind::Recording {
                    out_path: out.clone(),
                },
            })),
            subscribers: Mutex::new(Vec::new()),
            next_sub: AtomicU64::new(0),
            fake_mode: false,
            recorder_factory: None,
        };

        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "record".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "already recording");
            }
            other => panic!("expected err, got {other:?}"),
        }

        // Finalize the injected take so its capture thread stops.
        let mut active = shared.take.lock().unwrap().take().unwrap();
        active.engine.stop().unwrap();
        std::fs::remove_file(&out).ok();
    }

    #[test]
    fn read_line_bounds_and_strips_the_newline() {
        let data: &[u8] = b"{\"v\":1}\n";
        let mut reader = std::io::BufReader::new(data);
        let mut pending = Vec::new();
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Data(ref d) if d == b"{\"v\":1}"
        ));
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Eof
        ));
    }

    #[test]
    fn read_line_keeps_partial_lines_across_idle_polls() {
        // A client sends half of a request, waits (the daemon sees a
        // WouldBlock and returns Idle), then completes it: the bytes in
        // flight must not be lost, and the connection must not be dropped.
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.set_nonblocking(true).unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut reader = BufReader::new(rx);
        let mut pending: Vec<u8> = Vec::new();

        tx.write_all(b"{\"v\":1,\"id\":\"abc\",\"ty").unwrap();
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Idle
        ));

        tx.write_all(b"pe\":\"request\",\"cmd\":\"status\"}\n")
            .unwrap();
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"abc\",\"type\":\"request\",\"cmd\":\"status\"}"
        ));
        assert!(pending.is_empty(), "pending must reset after a line");
    }

    #[test]
    fn read_line_preserves_pipelined_lines_in_one_read() {
        let (mut tx, rx) = UnixStream::pair().unwrap();
        tx.set_nonblocking(true).unwrap();
        rx.set_nonblocking(true).unwrap();
        let mut reader = BufReader::new(rx);
        let mut pending: Vec<u8> = Vec::new();

        tx.write_all(b"{\"v\":1,\"id\":\"1\"}\n{\"v\":1,\"id\":\"2\"}\n")
            .unwrap();
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"1\"}"
        ));
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"2\"}"
        ));
        assert!(matches!(
            read_line(&mut reader, &mut pending).unwrap(),
            Line::Idle
        ));
    }

    // --- Ticket 02: state / position / error events to subscribers ---

    #[test]
    fn subscribe_sets_the_connection_event_filter() {
        let (shared, client) = subscriber_state(&["state"]);
        let env = respond(
            Message::Request {
                id: "sub".into(),
                cmd: "subscribe".into(),
                events: Some(vec!["state".into(), "position".into(), "error".into()]),
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        match env.message {
            Message::Ok { id, result } => {
                assert_eq!(id, "sub");
                assert_eq!(result, json!({"events": ["state", "position", "error"]}));
            }
            other => panic!("expected ok, got {other:?}"),
        }
        let sub = shared.subscribers.lock().unwrap();
        assert_eq!(
            sub[0].events,
            vec![
                "state".to_string(),
                "position".to_string(),
                "error".to_string()
            ]
        );
        drop(sub);
        drop(client);
    }

    #[test]
    fn subscribe_rejects_unknown_and_empty_event_lists() {
        let shared = idle_state();
        for (events, expected) in [
            (Some(vec!["bogus".into()]), "unknown event: bogus"),
            (Some(vec![]), "subscribe requires at least one event"),
            (None, "subscribe requires at least one event"),
        ] {
            let env = respond(
                Message::Request {
                    id: "abc".into(),
                    cmd: "subscribe".into(),
                    events,
                    port: None,
                    key: None,
                },
                &shared,
                Some(1),
            );
            match env.message {
                Message::Err { id, error } => {
                    assert_eq!(id.as_deref(), Some("abc"));
                    assert_eq!(error, expected);
                }
                other => panic!("expected err, got {other:?}"),
            }
        }
    }

    #[test]
    fn config_notify_marks_whitelisted_eligible_and_stages_others() {
        let shared = idle_state();
        for (key, effect) in [
            ("tempo[0].bpm", "eligible"),
            ("meter[1].numerator", "eligible"),
            ("tracks[0].clips", "eligible"),
            ("playback.loops[0].end", "eligible"),
            ("buses[0].channel.output.port", "eligible"),
            ("metronome.output.port", "eligible"),
            ("metronome.enabled", "eligible"),
            ("folder", "staged"),
            ("name", "staged"),
            ("ports.inputs", "staged"),
        ] {
            let env = respond(
                Message::Request {
                    id: "abc".into(),
                    cmd: "config".into(),
                    events: None,
                    port: None,
                    key: Some(key.into()),
                },
                &shared,
                None,
            );
            match env.message {
                Message::Ok { id, result } => {
                    assert_eq!(id, "abc");
                    assert_eq!(result["effect"], effect, "key {key}");
                }
                other => panic!("expected ok for {key}, got {other:?}"),
            }
        }
    }

    #[test]
    fn config_notify_without_a_key_is_refused() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "config".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "config requires a key");
            }
            other => panic!("expected err, got {other:?}"),
        }
    }

    #[test]
    fn config_ack_is_broadcast_to_config_subscribers() {
        let (shared, client) = subscriber_state(&["config"]);
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "config".into(),
                events: None,
                port: None,
                key: Some("folder".into()),
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let mut reader = event_reader(&client);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "config");
        assert_eq!(event["key"], "folder");
        assert_eq!(event["effect"], "staged");
        drop(shared);
    }

    #[test]
    fn tempo_config_notify_rebases_live_and_errs_on_a_malformed_map() {
        let dir = std::env::temp_dir().join(format!("carma_daemon_live_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.join("project.json");
        std::fs::write(
            &project,
            r#"{"ports":{"inputs":[{"id":"in-1","name":"Fake Input 2","hardware_channels":[1,2]}],"outputs":[{"id":"out-main","name":"Fake Headphones"}]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();
        let mut shared = idle_state();
        shared.config_path = project.clone();
        shared.fake_mode = true;

        // A metronome take starts.
        let env = respond(
            Message::Request {
                id: "rec".into(),
                cmd: "record".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

        // A valid live tempo change while the take runs is acked eligible
        // (the rebase itself is exercised at the engine level).
        let env = respond(
            Message::Request {
                id: "c1".into(),
                cmd: "config".into(),
                events: None,
                port: None,
                key: Some("tempo[0].bpm".into()),
            },
            &shared,
            None,
        );
        match env.message {
            Message::Ok { id, result } => {
                assert_eq!(id, "c1");
                assert_eq!(result["effect"], "eligible");
            }
            other => panic!("expected ok, got {other:?}"),
        }

        // Rewrite the document with a malformed tempo, then notify: the apply
        // cannot marshal it, so the notify answers a sync err (the old grid
        // keeps playing).
        std::fs::write(
            &project,
            r#"{"ports":{"inputs":[{"id":"in-1","name":"Fake Input 2"}],"outputs":[{"id":"out-main","name":"Fake Headphones"}]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":"abc"}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();
        let env = respond(
            Message::Request {
                id: "c2".into(),
                cmd: "config".into(),
                events: None,
                port: None,
                key: Some("tempo[0].bpm".into()),
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("c2"));
                assert!(
                    error.contains("tempo"),
                    "expected a tempo error, got {error}"
                );
            }
            other => panic!("expected err, got {other:?}"),
        }

        // The take still stops cleanly after both notifies.
        let env = respond(
            Message::Request {
                id: "stp".into(),
                cmd: "stop".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reload_validates_the_document_and_broadcasts_its_ack() {
        let dir = std::env::temp_dir().join(format!("carma_daemon_reload_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), r#"{"name":"ok"}"#).unwrap();

        let (mut shared, client) = subscriber_state(&["reload"]);
        shared.config_path = dir.join("project.json");
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "reload".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        if let Message::Ok { result, .. } = env.message {
            assert_eq!(result, json!({"reloaded": true}));
        }
        let mut reader = event_reader(&client);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "reload");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reload_of_an_invalid_document_is_refused() {
        let dir =
            std::env::temp_dir().join(format!("carma_daemon_reloadbad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), r#"{ not json"#).unwrap();

        let mut shared = idle_state();
        shared.config_path = dir.join("project.json");
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "reload".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert!(error.starts_with("reload failed"), "{error}");
            }
            other => panic!("expected err, got {other:?}"),
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn broadcast_reaches_only_matching_subscribers() {
        let (shared, subscribed) = subscriber_state(&["state", "position"]);
        let (unsub_tx, unsub_rx) = UnixStream::pair().unwrap();
        shared.subscribers.lock().unwrap().push(Subscriber {
            id: 2,
            events: vec!["error".into()],
            writer: Arc::new(Mutex::new(unsub_tx)),
        });

        broadcast(
            &shared,
            &Message::State {
                state: "recording".into(),
            },
        );

        // The subscribed end receives the state event, and events carry no id.
        let mut reader = event_reader(&subscribed);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "state");
        assert_eq!(event["state"], "recording");
        assert!(event.get("id").is_none(), "events must not carry an id");

        // A subscriber of only `error` receives nothing.
        unsub_rx
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        let mut line = String::new();
        let got = BufReader::new(unsub_rx.try_clone().unwrap()).read_line(&mut line);
        assert!(
            got.is_err(),
            "a subscriber of other events must receive nothing, got: {line}"
        );
    }

    #[test]
    fn position_and_state_events_flow_to_subscribers_while_a_take_runs() {
        let dir = std::env::temp_dir().join(format!("carma_daemon_evts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("project.json"),
            r#"{
              "ports": {
                "inputs": [
                  {"id": "in-mono", "name": "Fake Input 1", "direction": "input", "hardware_channels": [2]}
                ],
                "outputs": [
                  {"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}
                ]
              }
            }"#,
        )
        .unwrap();
        let (shared, client) = subscriber_state(&["state", "position", "error"]);
        let shared = {
            let mut s = shared;
            s.config_path = dir.join("project.json");
            s.fake_mode = true;
            s
        };
        let mut reader = event_reader(&client);

        // record: ok, and the subscriber sees the recording transition.
        let env = respond(
            Message::Request {
                id: "rec".into(),
                cmd: "record".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "state");
        assert_eq!(event["state"], "recording");

        // A few supervisor ticks, paced like the daemon's ~20 Hz loop, produce
        // growing position events.
        let mut frames = Vec::new();
        for _ in 0..4 {
            sample_take(&shared);
            let event = read_event(&mut reader);
            assert_eq!(event["type"], "position");
            frames.push(event["frames"].as_u64().unwrap());
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(frames.windows(2).all(|w| w[0] <= w[1]), "{frames:?}");
        assert!(frames[3] > frames[0], "position must grow, got {frames:?}");

        // stop: ok, and the subscriber sees the idle transition.
        let env = respond(
            Message::Request {
                id: "stp".into(),
                cmd: "stop".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "state");
        assert_eq!(event["state"], "idle");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn position_events_report_the_cycling_position_inside_a_loop() {
        // A forever loop section [0, 4128) makes the daemon's position events
        // cycle inside the section instead of growing past its end.
        let dir = std::env::temp_dir().join(format!("carma_daemon_loop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tone = Vec::new();
        for _ in 0..4128 * 2 {
            tone.extend_from_slice(&0.25f32.to_le_bytes());
        }
        std::fs::write(
            dir.join("project.json"),
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "outputs": [
      {"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}
    ]
  },
  "sources": [ { "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 24272640 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "playback": {
    "start": { "audio": 0 },
    "loops": [
      { "id": "loop-1", "start": { "audio": 0 }, "end": { "audio": 24272640 }, "repeat_count": "forever", "enabled": true }
    ]
  },
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
        )
        .unwrap();
        // A float32 48k stereo WAV head (no RIFF decode needed by the test,
        // only by `send play`, which this scenario never reaches).
        let mut head = Vec::new();
        head.extend_from_slice(b"RIFF");
        head.extend_from_slice(&(36 + tone.len() as u32).to_le_bytes());
        head.extend_from_slice(b"WAVE");
        head.extend_from_slice(b"fmt ");
        head.extend_from_slice(&16u32.to_le_bytes());
        head.extend_from_slice(&3u16.to_le_bytes());
        head.extend_from_slice(&2u16.to_le_bytes());
        head.extend_from_slice(&48000u32.to_le_bytes());
        head.extend_from_slice(&(48000u32 * 2 * 4).to_le_bytes());
        head.extend_from_slice(&8u16.to_le_bytes());
        head.extend_from_slice(&32u16.to_le_bytes());
        head.extend_from_slice(b"data");
        head.extend_from_slice(&(tone.len() as u32).to_le_bytes());
        let mut file = vec![0u8; 0];
        file.extend_from_slice(&head);
        file.extend_from_slice(&tone);
        std::fs::create_dir_all(dir.join("media")).unwrap();
        std::fs::write(dir.join("media/tone.wav"), file).unwrap();

        let (mut shared, client) = subscriber_state(&["state", "position"]);
        shared.config_path = dir.join("project.json");
        shared.fake_mode = true;
        let mut reader = event_reader(&client);

        let env = respond(
            Message::Request {
                id: "pl".into(),
                cmd: "play".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let state = read_event(&mut reader);
        assert_eq!(state["type"], "state");
        assert_eq!(state["state"], "playing");

        // Supervisor ticks: every position event lies inside the section.
        let mut frames = Vec::new();
        for _ in 0..6 {
            sample_take(&shared);
            let event = read_event(&mut reader);
            assert_eq!(event["type"], "position");
            frames.push(event["frames"].as_u64().unwrap());
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(
            frames.iter().all(|&f| f < 4128),
            "positions must cycle inside the section, got {frames:?}"
        );
        assert!(
            frames.iter().any(|&f| f > 0),
            "positions must advance, got {frames:?}"
        );

        let env = respond(
            Message::Request {
                id: "st".into(),
                cmd: "stop".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let idle = read_event(&mut reader);
        assert_eq!(idle["type"], "state");
        assert_eq!(idle["state"], "idle");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn disk_full_take_broadcasts_error_then_idle_and_finalizes_the_wav() {
        use recorder::testing::FailAfterWriter;
        use recorder::WavRecorder;
        use std::io::ErrorKind;

        let dir = std::env::temp_dir().join(format!("carma_daemon_df_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("project.json"),
            r#"{
              "ports": {
                "inputs": [
                  {"id": "in-mono", "name": "Fake Input 1", "direction": "input", "hardware_channels": [2]}
                ],
                "outputs": [
                  {"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}
                ]
              }
            }"#,
        )
        .unwrap();

        // Room for 300 stereo frames of body before writes start failing.
        let budget = 300 * 2 * 3;
        let factory: ServerRecorderFactory = Arc::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, 48_000, 2)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        });
        let (mut shared, client) = subscriber_state(&["error", "state"]);
        shared.config_path = dir.join("project.json");
        shared.recorder_factory = Some(factory);
        shared.fake_mode = true;
        let mut reader = event_reader(&client);

        let env = respond(
            Message::Request {
                id: "rec".into(),
                cmd: "record".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        // The subscriber (which opted into `state`) sees the recording
        // transition first, like any take start.
        let recording = read_event(&mut reader);
        assert_eq!(recording["type"], "state");
        assert_eq!(recording["state"], "recording");

        // The worker dies on disk full within the first block; the supervisor
        // must notice, finalize the partial WAV and broadcast error then idle.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while shared.take.lock().unwrap().is_some() {
            sample_take(&shared);
            assert!(
                std::time::Instant::now() < deadline,
                "take never finalized after the write error"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let error = read_event(&mut reader);
        assert_eq!(error["type"], "error");
        assert!(
            error["error"].as_str().unwrap().contains("disk full"),
            "error must name the failure: {error}"
        );
        let idle = read_event(&mut reader);
        assert_eq!(idle["type"], "state");
        assert_eq!(idle["state"], "idle");

        // The partial WAV was finalized: a valid header matching the frames
        // written before the failure.
        let media = dir.join("media");
        let wavs: Vec<_> = std::fs::read_dir(&media)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
            .collect();
        assert_eq!(wavs.len(), 1, "one partial take: {wavs:?}");
        let h = recorder::read_wav_header(&wavs[0]).unwrap();
        assert_eq!(u64::from(h.num_frames), 300);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stop_of_a_take_that_died_on_disk_full_broadcasts_error_then_idle() {
        // The write error races the supervisor: the worker dies, and `stop`
        // is the request that empties the slot before a supervisor tick runs.
        // The stop path itself must announce the failure and the idle
        // transition, or subscribers stay stuck on "recording".
        use recorder::testing::FailAfterWriter;
        use recorder::WavRecorder;
        use std::io::ErrorKind;

        let dir =
            std::env::temp_dir().join(format!("carma_daemon_stopfail_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("project.json"),
            r#"{
              "ports": {
                "inputs": [
                  {"id": "in-mono", "name": "Fake Input 1", "direction": "input", "hardware_channels": [2]}
                ],
                "outputs": [
                  {"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}
                ]
              }
            }"#,
        )
        .unwrap();

        let budget = 300 * 2 * 3;
        let factory: ServerRecorderFactory = Arc::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, 48_000, 2)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        });
        let (mut shared, client) = subscriber_state(&["error", "state"]);
        shared.config_path = dir.join("project.json");
        shared.recorder_factory = Some(factory);
        shared.fake_mode = true;
        let mut reader = event_reader(&client);

        let env = respond(
            Message::Request {
                id: "rec".into(),
                cmd: "record".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        let recording = read_event(&mut reader);
        assert_eq!(recording["type"], "state");
        assert_eq!(recording["state"], "recording");

        // Wait for the worker to die on the write error; the supervisor tick
        // never runs in this test, so the slot stays occupied until `stop`.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .map(|t| t.engine.write_error().is_some())
            .unwrap_or(false)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "worker never hit the write error"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let env = respond(
            Message::Request {
                id: "stp".into(),
                cmd: "stop".into(),
                events: None,
                port: None,
                key: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Err { .. }), "{env:?}");

        let error = read_event(&mut reader);
        assert_eq!(error["type"], "error");
        assert!(
            error["error"].as_str().unwrap().contains("disk full"),
            "error must name the failure: {error}"
        );
        let idle = read_event(&mut reader);
        assert_eq!(idle["type"], "state");
        assert_eq!(idle["state"], "idle");

        // The partial WAV was finalized like the supervisor path does.
        let media = dir.join("media");
        let wavs: Vec<_> = std::fs::read_dir(&media)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
            .collect();
        assert_eq!(wavs.len(), 1, "one partial take: {wavs:?}");
        let h = recorder::read_wav_header(&wavs[0]).unwrap();
        assert_eq!(u64::from(h.num_frames), 300);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn broadcast_drops_a_subscriber_that_cannot_take_writes() {
        let (shared, client) = subscriber_state(&["state"]);
        // A second subscriber whose peer end is gone: writes to it fail, and
        // the broadcast must drop it instead of stalling on it.
        let (dead_tx, dead_rx) = UnixStream::pair().unwrap();
        drop(dead_rx);
        shared.subscribers.lock().unwrap().push(Subscriber {
            id: 2,
            events: vec!["state".into()],
            writer: Arc::new(Mutex::new(dead_tx)),
        });

        broadcast(
            &shared,
            &Message::State {
                state: "recording".into(),
            },
        );

        let ids: Vec<u64> = shared
            .subscribers
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(
            ids,
            vec![1],
            "unwritable subscriber must be dropped: {ids:?}"
        );

        // The healthy subscriber still received the event.
        let mut reader = event_reader(&client);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "state");
        assert_eq!(event["state"], "recording");
    }
}
