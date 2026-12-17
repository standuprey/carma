//! Shared data types the daemon's modules all reach into: the process state
//! ([`ServerState`]), the one active session ([`ActiveSession`]), the
//! subscriber registry ([`Subscriber`]) and the injected recorder seam.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use engine::CarmaEngine;
use interfaces::{Recorder, RecorderError};
use serde_json::Value;

/// Builds the recorder backing one take; injectable so a disk-full take is
/// reproducible headless in daemon-level tests instead of filling a real disk.
/// `None` uses the engine's default WAV recorder.
pub type ServerRecorderFactory =
    Arc<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send + Sync>;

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

/// State shared by the accept loop and every control-connection thread: the
/// project path the daemon validates at start, the single take slot
/// (`record` refuses while it is occupied, `stop` empties it), the event
/// subscriber registry (each connection registers on connect and is dropped
/// on disconnect), the injectable recorder factory, and the capture-surface
/// mode resolved once from the environment at start.
pub struct ServerState {
    pub(crate) config_path: PathBuf,
    pub(crate) take: Mutex<Option<ActiveSession>>,
    /// Transient one-shot playhead from an idle `move`: the absolute timeline
    /// frame the next `send play` starts a fresh session from instead of
    /// `playback.start`, cleared (consumed) by that play. Only in daemon
    /// memory — never project.json — and it has no expiry; a later idle
    /// `move` overwrites it and a `record`/other command leaves it in place.
    pub(crate) playhead: Mutex<Option<u64>>,
    pub(crate) subscribers: Mutex<Vec<Subscriber>>,
    pub(crate) next_sub: AtomicU64,
    /// True when every device resolves against the fake surface
    /// (`CARMA_CAPTURE=fake`), so record/play run without a PipeWire daemon.
    /// Resolved once at daemon start; never re-read per request.
    pub(crate) fake_mode: bool,
    /// The daemon's one midi instrument channel per run: the bound midi
    /// socket server the `carma synth` process connects to, handed to every
    /// planned session whose midi lines render through the transport twin.
    /// `None` for fake runs (the in-process tone stays) and for fake runs
    /// without `CARMA_MIDI=transport`. The supervisor samples its pending
    /// announcements, so a dead synth is an `error` event and the daemon
    /// keeps serving.
    pub(crate) midi_link: Option<Arc<audio_io::MidiLink>>,
    pub(crate) recorder_factory: Option<ServerRecorderFactory>,
}

/// One control connection opted into the event stream: the event names it
/// subscribed to (an empty list means it receives no events) and the shared
/// writer handle used for both responses and broadcasts. The writer is a
/// transport-agnostic `Write` handle (currently backed by the Unix socket), so
/// the events/broadcast path never names a socket type.
pub struct Subscriber {
    pub(crate) id: u64,
    pub(crate) events: Vec<String>,
    pub(crate) writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

/// The daemon's one active session: a recording take (an engine capturing to
/// an output path) or a playback session (an engine rendering clip lines to
/// its sink). The single slot makes `record` and `play` mutually exclusive;
/// `stop` ends whichever is active.
pub struct ActiveSession {
    pub(crate) engine: CarmaEngine,
    pub(crate) kind: TakeKind,
    /// Whether the take's `state: recording` transition (its capture offset
    /// was reached) has been announced to subscribers. A fresh take starts
    /// false; the supervisor announces the transition once and sets it. For
    /// a take without a count-off (`recording_offset` 0) the record response
    /// already announced `recording`, so the field starts true and the
    /// supervisor never re-announces. Playback sessions never flip it.
    pub(crate) capture_announced: bool,
    /// Whether a playback session is armed as a capture pass: `send autom`
    /// during it gathers the episode that its stop merges into the document.
    /// An unarmed session discards the moves; takes are always recording and
    /// ignore the flag.
    pub(crate) arm: bool,
}

/// Which session occupies the daemon's single slot.
pub enum TakeKind {
    /// A take recording input to `out`. `audio_track` is the target track of
    /// a `send record --track <audio-id>` take — the stop appends the take's
    /// clip to that track in addition to registering the WAV as a source;
    /// `None` is today's plain take, which places no clip.
    Recording {
        out: PathBuf,
        audio_track: Option<String>,
    },
    /// A notes-only take (`send record --track <id>` of a midi track): no
    /// capture port, no WAV — pushed `note` commands gather an episode the
    /// stop merges into the target track as one clip.
    NotesOnly { track_id: String },
    /// A `send play` session rendering the project's clip lines.
    Playing,
}

impl TakeKind {
    /// Whether the slot holds a recording take (vs a playback session),
    /// audio or notes-only.
    pub(crate) fn is_recording(&self) -> bool {
        matches!(
            self,
            TakeKind::Recording { .. } | TakeKind::NotesOnly { .. }
        )
    }
}

/// Outcome of a `stop` request.
pub enum StopResult {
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
