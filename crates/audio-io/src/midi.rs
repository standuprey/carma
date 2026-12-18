//! The MIDI half of the audio/midi I/O seam: which instrument implementation
//! a session renders its midi lines through, chosen per device surface exactly
//! like the output sink (`FakeOutputSink` vs `PipeWireOutputSink`).
//!
//! Two twins stand behind the seam. The fake twin hands out the in-process
//! tone instrument: everything fake runs headless with the same deterministic
//! voice, and every test that renders midi through the engine uses it. The
//! transport twin is what a real run binds: the daemon owns one [`MidiLink`]
//! per run (one midi socket server), and every midi line's instrument renders
//! its window by sending the frame-stamped notes and position to the `carma
//! synth` process and reading back the rendered window — the same pure render
//! contract, across the process boundary, so the engine never changes when the
//! transport twin stands in.
//!
//! A dead or missing synth is handled, never fatal: the link renders silence,
//! flags one `announce` the daemon's supervisor broadcasts as an `error`
//! event, and re-attaches the next time the synth process connects — a
//! restart mid-playback lands back on the running session untouched.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use interfaces::CHANNELS;
use synth::{Instrument, TimedNote, ToneInstrument};

/// How long the transport waits for the synth's rendered window before
/// treating it as dead: a stall longer than this silences the midi lines and
/// flags an `error`, instead of hanging the engine's playback thread.
const RENDER_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a session-start handshake may take before the transport gives up:
/// loading a plugin — a heavy instrument especially — is real work that can
/// take well past the window timeout, and a host still loading is not dead.
/// The answer is bounded only by the load itself; once the session answers,
/// the window timeout applies again.
const SESSION_START_TIMEOUT: Duration = Duration::from_secs(60);

/// The midi socket path for `config` under the ambient runtime base
/// (`$XDG_RUNTIME_DIR` or `/tmp`), mirroring the control socket: the project
/// slug plus a `.midi` suffix. The daemon binds it (one per run), the synth
/// process connects to it.
pub fn midi_socket_path(config: &Path) -> Result<PathBuf, String> {
    let base = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/tmp"),
    };
    let abs = if config.is_absolute() {
        config.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("current dir: {e}"))?
            .join(config)
    };
    let dir = abs
        .parent()
        .ok_or_else(|| format!("cannot derive a midi socket slug from {}", config.display()))?;
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| format!("cannot derive a midi socket slug from {}", config.display()))?;
    Ok(base.join("carma").join(format!("{name}.midi.sock")))
}

/// The connection state behind the link: the current synth connection (its
/// stream plus one long-lived line reader, so buffered replies are never
/// re-ordered across render calls), whether the synth is dead/absent, the
/// instrument id of the plugin session the host is currently serving (so a
/// line with a different instrument re-selects it before its next window),
/// and one pending `error` announcement for the supervisor.
struct Shared {
    conn: Option<(UnixStream, std::io::BufReader<UnixStream>)>,
    dead: bool,
    current_session: Option<String>,
    announce: Option<String>,
    /// One-shot restart armed by [`MidiLink::restart_sessions`] (a transport
    /// `move`): the next session window re-sends its `session start` so the
    /// host (re)loads the instrument fresh, then the flag clears. Lines
    /// switching to a *different* instrument already reload via the normal
    /// selection path, so one consumption restarts every active pass.
    restart: bool,
    /// The instrument id whose session `start` the host refused — a permanent
    /// config/load problem (an unsupported format, an unloadable plugin), not
    /// a dead host. The instrument is parked: its windows render silence
    /// without re-sending the refused start, so the connection is not dropped
    /// and the synth is not respawned on every window. A move-restart, a
    /// selection of a different instrument, or a fresh host connection clears
    /// the park and retries.
    refused: Option<Box<str>>,
}

/// The daemon side of the midi socket transport. The daemon binds one
/// [`MidiLink`] per run; an accept thread takes the `carma synth` process's
/// connection and every midi line's transport-twin instrument renders through
/// it. The synth is a stateless window server — each render request carries
/// its own notes and position, each reply the window's audio — so one
/// connection serves every line, and any dead or missing synth means silence
/// plus one `announce` per failure episode.
pub struct MidiLink {
    /// The accept thread's stop flag; the thread exits and the socket file
    /// is removed when the link drops, so a later daemon run rebinds cleanly.
    stop: Arc<AtomicBool>,
    /// The connection state shared with the rendering instruments.
    shared: Arc<Mutex<Shared>>,
    /// The bound socket file, removed on drop.
    path: PathBuf,
}

impl Drop for MidiLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The transport-twin instrument: renders every window through the link, so a
/// real session's midi lines sound from the synth process and a dead synth
/// renders silence. A line bound to a registry instrument opens a plugin
/// session (`render_session`) before its windows; an unbound line keeps the
/// stateless window protocol. The in-process double stays the fake twin.
pub struct SynthTwin {
    link: Arc<MidiLink>,
    /// The `instruments[]` id whose plugin session the windows ride on;
    /// `None` for the tone double over the stateless window protocol.
    instrument: Option<Box<str>>,
    /// The host's remaining-ring report for the last session window this
    /// line rendered (0 for stateless windows and failed calls), so the
    /// midi line knows how long to keep drawing past its content.
    last_tail: u64,
}

impl Instrument for SynthTwin {
    fn render(&mut self, notes: &[TimedNote], position: u64, out: &mut [f32]) {
        match &self.instrument {
            Some(id) => {
                self.last_tail = self
                    .link
                    .render_session(id, notes, position, out)
                    .unwrap_or(0);
            }
            None => {
                let _ = self.link.render(notes, position, out);
                self.last_tail = 0;
            }
        }
    }

    fn remaining_tail(&self) -> u64 {
        self.last_tail
    }
}

impl MidiLink {
    /// Binds the midi socket for `config` and starts the accept thread. A
    /// stale socket file nobody holds is rebound; parent dirs are created on
    /// demand. The link is the daemon's one instrument channel per run.
    pub fn bind(config: &Path) -> Result<Arc<Self>, String> {
        let path = midi_socket_path(config)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(_) => {
                // Probe the path like the control socket: a connection that
                // succeeds means a live daemon holds the socket (refuse it);
                // a failed connection means the socket file is stale (a dead
                // daemon, or anything else left at the path) — remove and
                // rebind. `is_file` would treat a leftover socket as "in
                // use", since a socket is not a regular file.
                match UnixStream::connect(&path) {
                    Ok(_) => {
                        return Err(format!(
                            "cannot bind midi socket {}: already in use",
                            path.display()
                        ));
                    }
                    Err(_) => {
                        std::fs::remove_file(&path)
                            .map_err(|e| format!("rebind midi socket {}: {e}", path.display()))?;
                        UnixListener::bind(&path).map_err(|e| {
                            format!("cannot bind midi socket {}: {e}", path.display())
                        })?
                    }
                }
            }
        };
        // Owner-only, like the control socket: the pipe carries unfiltered
        // note data for the project's instruments.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod midi socket {}: {e}", path.display()))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("midi listener {}: {e}", path.display()))?;
        let shared = Arc::new(Mutex::new(Shared {
            conn: None,
            dead: false,
            current_session: None,
            announce: None,
            restart: false,
            refused: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_shared = Arc::clone(&shared);
        let accept_stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("carma-midi-accept".into())
            .spawn(move || loop {
                if accept_stop.load(Ordering::Acquire) {
                    break;
                }
                match listener.accept() {
                    Ok((conn, _)) => {
                        // The synth (re)attached: the new connection serves
                        // every following render; a dead one is dropped.
                        let _ = conn.set_read_timeout(Some(RENDER_TIMEOUT));
                        let mut inner = accept_shared.lock().unwrap();
                        match conn.try_clone() {
                            Ok(writer) => {
                                inner.conn = Some((writer, std::io::BufReader::new(conn)));
                                inner.dead = false;
                                // A fresh host starts with no session; the
                                // next line re-selects its instrument. A
                                // stale move-restart does not survive a
                                // reconnection: the new host has no session
                                // to restart anyway.
                                inner.current_session = None;
                                inner.announce = None;
                                inner.restart = false;
                                inner.refused = None;
                            }
                            Err(_) => {
                                inner.conn = None;
                                if !inner.dead {
                                    inner.dead = true;
                                    inner.announce = Some(
                                        "synth process connected but could not be read; midi lines are silent".into(),
                                    );
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .map_err(|e| format!("spawn midi accept thread: {e}"))?;
        Ok(Arc::new(MidiLink { stop, shared, path }))
    }

    /// The one pending `error` announcement (a synth failure episode), taken
    /// by the supervisor so subscribers hear it at most once per episode.
    pub fn consume_announce(&self) -> Option<String> {
        self.shared.lock().unwrap().announce.take()
    }

    /// Arms a session restart: a transport `move` (the engine's
    /// `jump_playback` rebasing the walk). The next session window re-sends
    /// its `session start`, so the host (re)loads the instrument with fresh
    /// state and the pass restarts from wherever the move landed. A parked
    /// refusal — an instrument whose start the host refused — is retried by
    /// the same restart (one attempt; a still-refusing host re-parks it).
    /// Pure-window lines are unaffected: they never hold memory to reset.
    pub fn restart_sessions(&self) {
        self.shared.lock().unwrap().restart = true;
    }

    /// Renders one window through the synth connection: the frame-stamped
    /// notes and position go out, the rendered window comes back. A dead,
    /// absent or stalled synth answers silence and marks the failure episode
    /// (once); a later connection clears it.
    pub(crate) fn render(
        &self,
        notes: &[TimedNote],
        position: u64,
        out: &mut [f32],
    ) -> Result<(), String> {
        use std::io::{BufRead, Write};
        let frames = out.len() / CHANNELS;
        let request = synth::wire::RenderRequest {
            position,
            frames,
            notes: notes.to_vec(),
        };
        let mut line = serde_json::to_string(&request).map_err(|e| format!("encode: {e}"))?;
        line.push('\n');
        let mut inner = self.shared.lock().unwrap();
        if inner.conn.is_none() {
            // No synth: silent window, one announcement per episode.
            return self
                .silent(&mut inner, "synth process is absent; midi lines are silent")
                .map(|_| ());
        }
        let (writer, reader) = inner.conn.as_mut().expect("conn present");
        match writer.write_all(line.as_bytes()) {
            Ok(()) => {}
            Err(_) => {
                return self
                    .silent(&mut inner, "synth process died; midi lines are silent")
                    .map(|_| ())
            } // died between windows
        }
        let mut reply = String::new();
        match reader.read_line(&mut reply) {
            Ok(0) | Err(_) => {
                return self
                    .silent(&mut inner, "synth process died; midi lines are silent")
                    .map(|_| ())
            } // died or stalled
            Ok(_) => {}
        }
        drop(inner);
        let value: synth::wire::RenderReply = serde_json::from_str(reply.trim())
            .map_err(|e| format!("the synth sent a malformed render reply: {e}"))?;
        let expected = frames.saturating_mul(CHANNELS);
        if value.audio.len() != expected {
            return Err(format!(
                "the synth returned {} samples for a {frames}-frame window (expected {expected})",
                value.audio.len()
            ));
        }
        out.copy_from_slice(&value.audio);
        Ok(())
    }

    /// Renders one window through a plugin session: unless the current
    /// session already is this line's instrument **and** no restart is armed,
    /// a session `start` first (re)selects it — selecting the same instrument
    /// again after a move-restart (re)loads it fresh; a host `err` answer
    /// dies like a dead host with the refusal as the one announcement. Then
    /// the session window request goes out, the rendered audio comes back and
    /// the host's remaining-ring report is returned. A `start` for the same
    /// instrument by itself used to be a no-op on the host; the move-restart
    /// requires every `start` to (re)load, so several lines sharing one
    /// instrument keep riding one session exactly as before.
    pub(crate) fn render_session(
        &self,
        instrument_id: &str,
        notes: &[TimedNote],
        position: u64,
        out: &mut [f32],
    ) -> Result<u64, String> {
        use std::io::{BufRead, Write};
        let frames = out.len() / CHANNELS;
        let mut line = serde_json::to_string(&synth::wire::SessionCommand::Start {
            instrument: instrument_id.to_string(),
            sample_rate: interfaces::SAMPLE_RATE,
        })
        .map_err(|e| format!("encode: {e}"))?;
        line.push('\n');
        let mut inner = self.shared.lock().unwrap();
        if inner.conn.is_none() {
            return self.silent(&mut inner, "synth process is absent; midi lines are silent");
        }
        // A move-restart forces a fresh selection even for the currently
        // loaded instrument; it is consumed by the first session window, and
        // every other line either switches instruments (which reloads via
        // the selection path) or shares this instrument's fresh session. It
        // also retries a parked refusal: the instrument may have been fixed.
        let restart = inner.restart;
        if restart {
            inner.restart = false;
            inner.refused = None;
        }
        // A parked refusal renders silence without re-sending the refused
        // start: the host would refuse again, and the old silent path dropped
        // the connection (the synth exited and was respawned) on every
        // window. A move-restart above or a fresh host connection retries.
        if inner.refused.as_deref() == Some(instrument_id) {
            return Ok(0);
        }
        if inner.current_session.as_deref() != Some(instrument_id) || restart {
            let (writer, reader) = inner.conn.as_mut().expect("conn present");
            // Loading a plugin is real work, not a stall: a heavy instrument
            // may take well past the window timeout, and a host still loading
            // is not dead. The window timeout applies again after the
            // handshake answers. (Both stream clones share the socket, so
            // either could carry it; set it on the reader that actually
            // blocks in `read_line`.)
            let _ = reader
                .get_ref()
                .set_read_timeout(Some(SESSION_START_TIMEOUT));
            match writer.write_all(line.as_bytes()) {
                Ok(()) => {}
                Err(_) => {
                    return self.silent(&mut inner, "synth process died; midi lines are silent")
                }
            }
            let mut reply = String::new();
            match reader.read_line(&mut reply) {
                Ok(0) | Err(_) => {
                    return self.silent(&mut inner, "synth process died; midi lines are silent")
                }
                Ok(_) => {}
            }
            let _ = reader.get_ref().set_read_timeout(Some(RENDER_TIMEOUT));
            let answer: synth::wire::HostReply = serde_json::from_str(reply.trim())
                .map_err(|e| format!("the synth sent a malformed session reply: {e}"))?;
            match answer {
                synth::wire::HostReply::Session(synth::wire::SessionAnswer::Ok) => {
                    inner.current_session = Some(instrument_id.to_string());
                    // A live selection after a parked refusal recovers the
                    // episode: a later failure announces again instead of
                    // staying muted by the earlier refusal.
                    inner.dead = false;
                }
                synth::wire::HostReply::Session(synth::wire::SessionAnswer::Err { error }) => {
                    // The host refused the instrument (an unsupported format,
                    // an unloadable plugin): a permanent config problem, not
                    // a dead host. Park the instrument — refusal announced
                    // once, then silence until a move-restart or a fresh host
                    // connection retries — instead of the old dead-host
                    // cycle of dropping the connection (the synth exits, the
                    // daemon respawns it, the next window refuses again).
                    inner.refused = Some(instrument_id.into());
                    if !inner.dead {
                        inner.dead = true;
                        inner.announce =
                            Some(format!("instrument {instrument_id} refused: {error}"));
                    }
                    return Ok(0);
                }
                synth::wire::HostReply::Audio(_) => {
                    return self.silent(
                        &mut inner,
                        &format!("the synth answered audio to a session start for {instrument_id}"),
                    );
                }
            }
        }
        let mut request = serde_json::to_string(&synth::wire::SessionWindowEnvelope {
            window: synth::wire::SessionWindow {
                position,
                frames,
                notes: notes.to_vec(),
            },
        })
        .map_err(|e| format!("encode: {e}"))?;
        request.push('\n');
        let (writer, reader) = inner.conn.as_mut().expect("conn present");
        match writer.write_all(request.as_bytes()) {
            Ok(()) => {}
            Err(_) => return self.silent(&mut inner, "synth process died; midi lines are silent"),
        }
        let mut reply = String::new();
        match reader.read_line(&mut reply) {
            Ok(0) | Err(_) => {
                return self.silent(&mut inner, "synth process died; midi lines are silent")
            }
            Ok(_) => {}
        }
        let value: synth::wire::HostReply = serde_json::from_str(reply.trim())
            .map_err(|e| format!("the synth sent a malformed render reply: {e}"))?;
        let (audio, tail): (Vec<f32>, u64) = match value {
            synth::wire::HostReply::Audio(render) => (render.audio, render.tail.unwrap_or(0)),
            synth::wire::HostReply::Session(synth::wire::SessionAnswer::Err { error }) => {
                // The plugin died mid-window: the episode ends like a dead
                // host, with the host's own error announced once.
                return self.silent(&mut inner, &error);
            }
            synth::wire::HostReply::Session(synth::wire::SessionAnswer::Ok) => {
                return self.silent(
                    &mut inner,
                    "the synth answered a session start to a render window",
                );
            }
        };
        drop(inner);
        let expected = frames.saturating_mul(CHANNELS);
        if audio.len() != expected {
            return Err(format!(
                "the synth returned {} samples for a {frames}-frame window (expected {expected})",
                audio.len()
            ));
        }
        out.copy_from_slice(&audio);
        Ok(tail)
    }

    /// The window stays silent; the current connection (if any) is dropped
    /// and the given failure announcement is flagged for the supervisor at
    /// most once per failure episode.
    fn silent(&self, inner: &mut Shared, message: &str) -> Result<u64, String> {
        inner.conn = None;
        inner.current_session = None;
        inner.restart = false;
        // A genuinely dead host starts a fresh episode: the next connection
        // retries any parked refusal too.
        inner.refused = None;
        if !inner.dead {
            inner.dead = true;
            inner.announce = Some(message.to_string());
        }
        Ok(0)
    }
}

/// The instrument for a session's midi lines: the in-process tone double
/// when no transport link is wired (every fake run and every test — the id
/// is ignored there, a fake run never touches a host process), the transport
/// twin when the daemon handed its midi link to the plan (real runs, and
/// tests that force the transport under fake audio). A bound line passes its
/// resolved `instruments[]` id so the twin opens the matching plugin session;
/// an unbound line uses the stateless window protocol. The engine never
/// knows which it got.
pub fn midi_instrument(
    link: Option<Arc<MidiLink>>,
    instrument: Option<&str>,
) -> Box<dyn Instrument> {
    match link {
        Some(link) => Box::new(SynthTwin {
            link,
            instrument: instrument.map(Into::into),
            last_tail: 0,
        }),
        None => Box::new(ToneInstrument::new()),
    }
}
