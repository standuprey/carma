//! The Unix transport: the control socket the daemon binds and clients
//! connect to, the per-connection read/write primitives and the size caps.
//! Every concrete socket type in the daemon lives here and in [`conn`], so a
//! later transport (e.g. WebSocket) or platform can swap them without the
//! command, session or event layers naming a socket type.

use std::env;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use crate::state::DaemonError;

/// Hard cap on concurrent control connections and on one request line. The
/// daemon is a local control plane, but the caps keep a misbehaving client
/// from exhausting threads or growing the daemon's memory with a single
/// never-terminating line.
pub(crate) const MAX_CONNECTIONS: usize = 64;
pub(crate) const MAX_LINE: usize = 64 * 1024;

/// The runtime base directory: `$XDG_RUNTIME_DIR` when set, else `/tmp` (the
/// sandbox-friendly fallback for daemons started without a session bus).
pub fn runtime_base() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/tmp"),
    }
}

/// The project slug: the config file's parent folder name, so a project
/// scaffolded by `carma create` (`<base>/good_carma/project.json`) shares one
/// slug with any subprocess that resolves the same project.
pub fn slug(config: &Path) -> Result<String, DaemonError> {
    let abs = if config.is_absolute() {
        config.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|e| DaemonError::Io(format!("current dir: {e}")))?
            .join(config)
    };
    let dir = abs
        .parent()
        .ok_or_else(|| DaemonError::NoSlug(config.display().to_string()))?;
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| DaemonError::NoSlug(config.display().to_string()))?;
    Ok(name.to_string())
}

/// The control socket path for `config` under an explicit runtime base.
fn socket_path_in(base: &Path, config: &Path) -> Result<PathBuf, DaemonError> {
    Ok(base.join("carma").join(format!("{}.sock", slug(config)?)))
}

/// The control socket path for `config` under the ambient runtime base
/// (`$XDG_RUNTIME_DIR` or `/tmp`). The daemon binds it, its clients connect
/// to it.
pub fn socket_path(config: &Path) -> Result<PathBuf, DaemonError> {
    socket_path_in(&runtime_base(), config)
}

/// The bound control listener plus the socket file it lives at, so a later
/// start rebinds cleanly after the previous one is removed.
pub struct ServerListener {
    listener: UnixListener,
    path: PathBuf,
}

impl ServerListener {
    /// Binds the control socket for `config`: parent dir created on demand, a
    /// socket nobody holds rebound stale, and the socket file made owner-only
    /// (mode 0600). A live second daemon on the same project is refused.
    pub fn bind(config: &Path) -> Result<Self, DaemonError> {
        let path = socket_path(config)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| DaemonError::Io(format!("create {}: {e}", dir.display())))?;
        }
        if path.exists() {
            match UnixStream::connect(&path) {
                Ok(_) => {
                    return Err(DaemonError::AlreadyRunning(path.display().to_string()));
                }
                Err(_) => {
                    std::fs::remove_file(&path)
                        .map_err(|e| DaemonError::Io(format!("remove stale socket: {e}")))?;
                }
            }
        }
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                return Err(DaemonError::AlreadyRunning(path.display().to_string()));
            }
            Err(e) => {
                return Err(DaemonError::Io(format!("bind {}: {e}", path.display())));
            }
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| DaemonError::Io(format!("chmod socket: {e}")))?;
        Ok(Self { listener, path })
    }

    /// Switches the listener to non-blocking so the accept loop yields to a
    /// signal instead of blocking on a connection that never arrives.
    pub fn set_nonblocking(&self) -> Result<(), DaemonError> {
        self.listener
            .set_nonblocking(true)
            .map_err(|e| DaemonError::Io(format!("nonblocking: {e}")))
    }

    /// Non-blocking accept: a `WouldBlock` error means no connection is
    /// waiting yet (the caller backs off and polls again).
    pub fn accept(&self) -> std::io::Result<UnixStream> {
        self.listener.accept().map(|(stream, _)| stream)
    }

    /// Removes the socket file; a no-op if it is already gone.
    pub fn remove(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One accepted client connection: a non-blocking Unix stream wrapped so the
/// per-connection loop can split it into a reader and a shared `Write` handle
/// (the same socket the response and broadcast paths write through). `Write`
/// is implemented so it can be boxed into the subscriber registry without the
/// event layer naming a socket type.
pub struct Conn(UnixStream);

impl Conn {
    pub fn new(stream: UnixStream) -> Self {
        Self(stream)
    }

    /// Makes the connection non-blocking (shared by the reader and writer
    /// clones): a full writer buffer is handled by the caller, never a block.
    pub fn set_nonblocking(&self) -> std::io::Result<()> {
        self.0.set_nonblocking(true)
    }

    /// A `BufReader` over a clone of this connection's socket, kept separate
    /// from the writer handle so responses never interleave with the reads.
    pub fn clone_reader(&self) -> std::io::Result<BufReader<UnixStream>> {
        Ok(BufReader::new(self.0.try_clone()?))
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// One line read from a control connection.
pub enum Line {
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
pub fn read_line<R: std::io::BufRead>(
    reader: &mut R,
    pending: &mut Vec<u8>,
) -> std::io::Result<Line> {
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

/// Writes one newline-terminated line, retrying briefly while the peer's
/// socket buffer is full so a slow-but-alive reader still gets its reply; a
/// peer that stays full longer is dropped by the caller.
pub fn write_with_retry<W: Write>(writer: &mut W, text: &str) -> std::io::Result<()> {
    let line = format!("{text}\n");
    for _ in 0..5 {
        match writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.flush())
        {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            other => return other,
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "peer not reading responses",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_the_project_parent_folder_name() {
        let p = Path::new("/tmp/scratch/good_carma/project.json");
        assert_eq!(slug(p).unwrap(), "good_carma");
    }

    #[test]
    fn socket_path_lives_under_the_runtime_carma_dir() {
        let base = Path::new("/run/user/1000");
        let p = Path::new("/tmp/good_carma/project.json");
        assert_eq!(
            socket_path_in(base, p).unwrap(),
            Path::new("/run/user/1000/carma/good_carma.sock")
        );
    }
}
