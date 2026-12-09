//! The carma daemon: a long-lived process speaking the JSONL `protocol` over
//! a Unix socket. It owns the engine and the project context: `record` plans
//! and starts a take (`plan_record` semantics, first input port), `stop`
//! finalizes it, and `status` reports the idle/recording snapshot with the
//! growing written-frame count. The take lives in daemon memory only; the
//! event stream (state/position/error) arrives later.

#![forbid(unsafe_code)]

mod socket;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use engine::CarmaEngine;
use interfaces::Engine;
use protocol::{Envelope, Message, VERSION};
use serde_json::{json, Value};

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
/// project path the daemon validates at start and the single take slot
/// (`record` refuses while it is occupied, `stop` empties it).
struct ServerState {
    config_path: PathBuf,
    take: Mutex<Option<ActiveTake>>,
}

/// The daemon's one in-memory take: the running engine plus the destination it
/// was started on, so `stop` finalizes it and `status` reports its frame
/// count and output path.
struct ActiveTake {
    engine: CarmaEngine,
    out_path: PathBuf,
}

impl Daemon {
    /// Validates the project context (same fail-fast "not a project" as
    /// `record`) and binds the control socket. A second daemon on the same
    /// project is refused while the first is alive; a socket nobody holds is
    /// stale and rebound. The socket file is owner-only (mode 0600).
    pub fn start(config: &Path) -> Result<Self, DaemonError> {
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
        let shared = Arc::new(ServerState {
            config_path: config.to_path_buf(),
            take: Mutex::new(None),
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
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(DaemonError::Io(format!("accept: {e}"))),
            }
        }
        // A take still running when the signal arrived must be finalized so the
        // WAV is left valid, not truncated mid-write.
        if let Some(active) = self.shared.take.lock().unwrap().take() {
            let mut engine = active.engine;
            let _ = engine.stop();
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
    /// The line exceeded `MAX_LINE` bytes without a newline.
    TooLong,
}

/// Reads one `\n`-terminated line of at most `MAX_LINE` bytes, so a client
/// sending an unending line cannot grow the daemon's memory without bound.
fn read_line<R: BufRead>(reader: &mut R) -> std::io::Result<Line> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            return Ok(if out.is_empty() {
                Line::Eof
            } else {
                Line::Data(out)
            });
        }
        if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
            out.extend_from_slice(&chunk[..pos]);
            return Ok(Line::Data(out));
        }
        out.extend_from_slice(&chunk[..n]);
        if out.len() > MAX_LINE {
            return Ok(Line::TooLong);
        }
    }
}

/// Serves one connection: reads one JSONL envelope per line, answers each
/// request on the same stream, and stops when the client goes away. A line
/// that is not a valid envelope gets an `err` without an id (there is none to
/// echo), and the connection stays open. A line under the wrong protocol
/// version gets an `err` echoing the request's id when it has one.
fn handle_conn(stream: UnixStream, shared: Arc<ServerState>) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut writer = stream;
    loop {
        let line = match read_line(&mut reader) {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong) => {
                if let Ok(text) = serde_json::to_string(&Envelope::new(Message::Err {
                    id: None,
                    error: "request line too long".into(),
                })) {
                    let _ = writeln!(writer, "{text}");
                    let _ = writer.flush();
                }
                break;
            }
            Ok(Line::Data(payload)) => String::from_utf8_lossy(&payload).into_owned(),
        };
        let response = match serde_json::from_str::<Envelope>(&line) {
            Ok(env) => respond_envelope(env, &shared),
            Err(_) => Envelope::new(Message::Err {
                id: None,
                error: "invalid request".into(),
            }),
        };
        if let Ok(text) = serde_json::to_string(&response) {
            let _ = writeln!(writer, "{text}");
            let _ = writer.flush();
        }
    }
}

/// Checks the wire version, then maps the request to its response. A message
/// under a version the daemon does not speak is refused with an `err`, echoing
/// the request's id when the message carries one.
fn respond_envelope(env: Envelope, shared: &ServerState) -> Envelope {
    if env.v != VERSION {
        return Envelope::new(Message::Err {
            id: message_id(&env.message),
            error: format!("unsupported protocol version: {}", env.v),
        });
    }
    respond(env.message, shared)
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
/// snapshot, `record` plans and starts a take (refused while one is active),
/// `stop` finalizes the active take (refused while idle), unknown commands get
/// an `err` echoing the request's id, and any non-request message is an `err`
/// without an id.
fn respond(msg: Message, shared: &ServerState) -> Envelope {
    match msg {
        Message::Request { id, cmd } => match cmd.as_str() {
            "status" => Envelope::new(Message::Ok {
                id,
                result: status_snapshot(shared),
            }),
            "record" => match take_record(shared) {
                Ok(result) => Envelope::new(Message::Ok { id, result }),
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "stop" => match take_stop(shared) {
                Ok(result) => Envelope::new(Message::Ok { id, result }),
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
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

/// Starts a take: re-opens the project file and plans it exactly like
/// `carma record` (first input port, default `media/take_<timestamp>.wav`,
/// count-off pre-roll and metronome line as configured), then starts the
/// engine and keeps it as the daemon's current take. Sync planning failures
/// (bad project, no input port, unresolved metronome route) surface before
/// anything starts. A second `record` while one take runs is refused.
fn take_record(shared: &ServerState) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_some() {
        return Err("already recording".into());
    }
    let fake = match std::env::var("CARMA_CAPTURE") {
        Ok(v) if v == "fake" => true,
        Ok(other) => return Err(format!("unknown CARMA_CAPTURE value: {other}")),
        Err(_) => false,
    };
    let plan = CarmaEngine::plan_record(&shared.config_path, None, None, fake)
        .map_err(|e| e.to_string())?;
    let out_path = plan.out_path.clone();
    let mut engine = plan.engine;
    if let Err(e) = engine.start(&out_path) {
        return Err(e.to_string());
    }
    *slot = Some(ActiveTake {
        engine,
        out_path: out_path.clone(),
    });
    Ok(json!({ "out": out_path }))
}

/// Finalizes the active take and reports the written frames. Idle daemons
/// refuse with `not recording`; an engine that stopped on a mid-take write
/// error surfaces it here after finalizing the partial WAV.
fn take_stop(shared: &ServerState) -> Result<Value, String> {
    let mut slot = shared.take.lock().unwrap();
    let Some(active) = slot.take() else {
        return Err("not recording".into());
    };
    let mut engine = active.engine;
    engine.stop().map_err(|e| e.to_string())?;
    let frames = engine.status().written_frames;
    Ok(json!({ "written_frames": frames }))
}

/// The daemon-held state snapshot: `state` is `recording` while a take runs
/// (`idle` otherwise), `position` grows with the recorded frame count, and
/// `take` carries the destination path of the active take (`null` while idle).
fn status_snapshot(shared: &ServerState) -> Value {
    let slot = shared.take.lock().unwrap();
    match &*slot {
        None => json!({ "state": "idle", "position": 0, "take": null }),
        Some(active) => json!({
            "state": "recording",
            "position": active.engine.status().written_frames,
            "take": { "out": active.out_path },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A fresh daemon state with no take and a placeholder project path.
    fn idle_state() -> ServerState {
        ServerState {
            config_path: PathBuf::from("project.json"),
            take: Mutex::new(None),
        }
    }

    #[test]
    fn status_request_answers_ok_with_the_idle_snapshot() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "status".into(),
            },
            &shared,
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
            },
            &shared,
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
                },
            },
            &shared,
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
    fn stop_with_no_take_answers_not_recording() {
        let shared = idle_state();
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "stop".into(),
            },
            &shared,
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "not recording");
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
            take: Mutex::new(Some(ActiveTake {
                engine,
                out_path: out.clone(),
            })),
        };

        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "record".into(),
            },
            &shared,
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
        assert!(matches!(
            read_line(&mut reader).unwrap(),
            Line::Data(ref d) if d == b"{\"v\":1}"
        ));
        assert!(matches!(read_line(&mut reader).unwrap(), Line::Eof));
    }
}
