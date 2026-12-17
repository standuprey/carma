//! The daemon process bootstrap: the long-lived [`Daemon`] that binds the
//! control listener, installs the signal handler, and runs the non-blocking
//! accept loop with the throttled supervisor sampling.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use interfaces::Engine;
use protocol::Message;

use crate::conn::handle_conn;
use crate::events::broadcast;
use crate::session::sample_take;
use crate::state::{DaemonError, ServerRecorderFactory, ServerState, TakeKind};
use crate::transport::{Conn, ServerListener, MAX_CONNECTIONS};

/// The long-lived daemon: a bound control listener plus the quit flag the
/// signal handler flips. The project context and the current take (at most one
/// engine) live in daemon memory, shared with every control connection.
pub struct Daemon {
    listener: ServerListener,
    quit: Arc<AtomicBool>,
    shared: Arc<ServerState>,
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
        let listener = ServerListener::bind(config)?;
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
        // The midi transport channel, one per daemon run: real runs bind it
        // (midi lines render through the `carma synth` process); fake runs
        // keep the in-process tone unless `CARMA_MIDI=transport` forces the
        // transport, which is how the headless dead-synth scenario exercises
        // the same path. A bad value fails fast at startup like `CARMA_CAPTURE`.
        let midi_forced = match std::env::var("CARMA_MIDI") {
            Ok(v) if v == "transport" => true,
            Ok(v) if v.is_empty() => false,
            Ok(other) => {
                return Err(DaemonError::Configure(format!(
                    "unknown CARMA_MIDI value: {other}"
                )));
            }
            Err(_) => false,
        };
        let midi_link = if !fake_mode || midi_forced {
            Some(
                audio_io::MidiLink::bind(config)
                    .map_err(|e| DaemonError::Configure(format!("midi socket: {e}")))?,
            )
        } else {
            None
        };
        // The plugin host, spawned once from `CARMA_HOST` (default: this
        // binary's `synth` subcommand against the same project). Only a
        // transport-bound daemon spawns a host — fake runs never touch a
        // host process. The host is not respawned: a dead or missing host
        // keeps the seam's silence-plus-one-error semantics, and the next
        // host connection re-attaches (the midi epic's manual flow and the
        // run sheets keep working, a newer `carma synth` included). A reaper
        // thread waits on the child so it never lingers as a zombie; the
        // host exits on its own when the daemon's socket closes.
        if midi_link.is_some() {
            let syntax = |e: &str| format!("host command: {e}");
            let (program, args) = match std::env::var("CARMA_HOST") {
                Ok(command) if !command.trim().is_empty() => {
                    let mut parts = command.split_whitespace();
                    let program = parts
                        .next()
                        .ok_or_else(|| DaemonError::Configure(syntax("empty CARMA_HOST")))?
                        .to_string();
                    (program, parts.map(str::to_string).collect::<Vec<_>>())
                }
                Ok(_) => return Err(DaemonError::Configure(syntax("empty CARMA_HOST"))),
                Err(_) => {
                    let exe = std::env::current_exe()
                        .map_err(|e| DaemonError::Configure(syntax(&e.to_string())))?;
                    (
                        exe.to_string_lossy().into_owned(),
                        vec![
                            "synth".to_string(),
                            "-c".to_string(),
                            config.to_string_lossy().into_owned(),
                        ],
                    )
                }
            };
            // The host reconnects to the midi socket it computes from the
            // same project, so it inherits this daemon's working directory
            // (the config path is passed verbatim, like a manual run).
            let mut child = std::process::Command::new(&program)
                .args(&args)
                .spawn()
                .map_err(|e| DaemonError::Configure(syntax(&format!("{program} {e}"))))?;
            std::thread::Builder::new()
                .name("carma-host-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                })
                .map_err(|e| DaemonError::Configure(syntax(&e.to_string())))?;
        }
        let shared = Arc::new(ServerState {
            config_path: config.to_path_buf(),
            take: Mutex::new(None),
            playhead: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
            next_sub: AtomicU64::new(0),
            fake_mode,
            midi_link,
            recorder_factory,
        });
        Ok(Self {
            listener,
            quit,
            shared,
        })
    }

    /// Serves the control socket until SIGINT/SIGTERM flips the quit flag,
    /// then removes the socket file so a later start rebinds cleanly. Each
    /// connection is handled on its own thread, capped at `MAX_CONNECTIONS`;
    /// the accept loop stays non-blocking so a signal ends the loop promptly.
    pub fn run(&mut self) -> Result<(), DaemonError> {
        self.listener.set_nonblocking()?;
        let active = Arc::new(AtomicUsize::new(0));
        let mut last_sample = Instant::now();
        loop {
            if self.quit.load(Ordering::Acquire) {
                break;
            }
            match self.listener.accept() {
                Ok(stream) => {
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
                        handle_conn(Conn::new(stream), shared);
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
                TakeKind::Recording { .. } | TakeKind::NotesOnly { .. } => {
                    // A notes-only take has no WAV to finalize; stopping joins
                    // its worker. The take's episode is not merged on a signal
                    // shutdown — the document stays as it was.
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
        self.listener.remove();
        Ok(())
    }
}
