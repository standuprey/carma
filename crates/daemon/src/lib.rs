//! The carma daemon: a long-lived process owning one `CarmaEngine` plus the
//! project context, speaking the JSONL `protocol` over a Unix socket. Ticket
//! 00 lands the socket server and the `status` command; record/stop and the
//! event stream are later tickets.

#![forbid(unsafe_code)]

mod socket;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use protocol::{Envelope, Message};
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
/// validates it up front; the engine is owned here from the record ticket on.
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
    /// connection is handled on its own thread; the accept loop stays
    /// non-blocking so a signal ends the loop promptly.
    pub fn run(&mut self) -> Result<(), DaemonError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|e| DaemonError::Io(format!("nonblocking: {e}")))?;
        loop {
            if self.quit.load(Ordering::Acquire) {
                break;
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    std::thread::spawn(move || handle_conn(stream));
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

/// Serves one connection: reads one JSONL envelope per line, answers each
/// request on the same stream, and stops when the client goes away. A line
/// that is not a valid envelope gets an `err` without an id (there is none to
/// echo), and the connection stays open.
fn handle_conn(stream: UnixStream) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut writer = stream;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let response = match serde_json::from_str::<Envelope>(&line) {
            Ok(env) => respond(env.message),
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

/// The daemon-held state snapshot. No take machinery exists yet (tickets
/// 01/02), so the shape is the stable idle snapshot clients can parse: state,
/// transport position in frames, and the current take (none while idle).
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
}
