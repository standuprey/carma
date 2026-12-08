//! The carma daemon: a long-lived process speaking the JSONL `protocol` over
//! a Unix socket. This change lands the socket server and the `status`
//! command; record/stop and the event stream arrive later, at which point the
//! daemon will own the engine and the project context.

#![forbid(unsafe_code)]

mod socket;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use protocol::{Envelope, Message, VERSION};
use serde_json::Value;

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
/// signal handler flips. The project context stays with the CLI (`-c`), which
/// validates it up front; the engine will be owned here once recording lands.
pub struct Daemon {
    listener: UnixListener,
    socket_path: PathBuf,
    quit: Arc<AtomicBool>,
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
        ctrlc::set_handler(move || flag.store(true, Ordering::Release))
            .map_err(|e| DaemonError::Signal(e.to_string()))?;
        Ok(Self {
            listener,
            socket_path,
            quit,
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
                    std::thread::spawn(move || {
                        handle_conn(stream);
                        acting.fetch_sub(1, Ordering::Release);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(DaemonError::Io(format!("accept: {e}"))),
            }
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
fn handle_conn(stream: UnixStream) {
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
            Ok(env) => respond_envelope(env),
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
fn respond_envelope(env: Envelope) -> Envelope {
    if env.v != VERSION {
        return Envelope::new(Message::Err {
            id: message_id(&env.message),
            error: format!("unsupported protocol version: {}", env.v),
        });
    }
    respond(env.message)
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

/// Maps one request message to one response: `status` answers with the idle
/// snapshot, unknown commands get an `err` echoing the request's id, and any
/// non-request message is an `err` without an id.
fn respond(msg: Message) -> Envelope {
    match msg {
        Message::Request { id, cmd } => match cmd.as_str() {
            "status" => Envelope::new(Message::Ok {
                id,
                result: status_snapshot(),
            }),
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

/// The daemon-held state snapshot. No take machinery exists yet, so the shape
/// is the stable idle snapshot clients can parse: state, transport position in
/// frames, and the current take (none while idle).
fn status_snapshot() -> Value {
    serde_json::json!({"state": "idle", "position": 0, "take": null})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_request_answers_ok_with_the_idle_snapshot() {
        let env = respond(Message::Request {
            id: "abc".into(),
            cmd: "status".into(),
        });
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
        let env = respond(Message::Request {
            id: "xyz".into(),
            cmd: "bogus".into(),
        });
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
        let env = respond(Message::State {
            state: "idle".into(),
        });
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
        let env = respond_envelope(Envelope {
            v: 999,
            message: Message::Request {
                id: "abc".into(),
                cmd: "status".into(),
            },
        });
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, "unsupported protocol version: 999");
            }
            other => panic!("expected err, got {other:?}"),
        }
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
