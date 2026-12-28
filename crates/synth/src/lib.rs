//! The instrument boundary: frame-stamped note data in, stereo audio out.
//!
//! The engine's midi lines render against one [`Instrument`]; the in-process
//! [`ToneInstrument`] is the seat-of-the-pants stand-in for whatever transport
//! binds a real instrument process later — both sit behind the same trait, so
//! the engine never changes when the process swap lands. Rendering is a pure
//! function of (notes, window position): a note with `start` exactly at the
//! window position sounds from its first frame, a note outside the window
//! contributes nothing, and a window can be rendered at any position, in any
//! order, any number of times with the identical result. That is what keeps
//! midi playback deterministic in tests and across loop folds.

#![deny(unsafe_code)]

use interfaces::{CHANNELS, SAMPLE_RATE};

pub mod wire;

mod soundbank;

pub use soundbank::SoundbankInstrument;

/// The CLAP hosting side of the midi seam. `unsafe_code` is denied across
/// the crate and allowed only here, where the one unavoidable call — loading
/// a user-configured CLAP library into the process — lives behind a safe,
/// documented wrapper ([`host::load_entry`]).
#[allow(unsafe_code)]
pub mod host;

/// Global audio-effect CLAP processing: validates plugin artifacts against a
/// fixed UI manifest and runs stereo chains.
#[allow(unsafe_code)]
pub mod effect;

/// One frame-stamped note: MIDI `pitch`/`velocity` 0–127, `start` on the
/// session timeline in frames, `gate` the note's length in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimedNote {
    pub pitch: u8,
    pub velocity: u8,
    pub start: u64,
    pub gate: u64,
}

/// The note-data → audio boundary every midi line renders through.
pub trait Instrument: Send {
    /// Renders `notes` (whose frames are on the session timeline) into `out`
    /// for the window starting at `position` on that timeline, **adding** to
    /// whatever `out` already holds. A note contributes only to the frames of
    /// `[position, position + out.len()/CHANNELS)` that overlap its
    /// `[start, start + gate)` span.
    fn render(&mut self, notes: &[TimedNote], position: u64, out: &mut [f32]);

    /// The instrument's remaining ring, in frames, after its last rendered
    /// window: how long the midi line must keep drawing audio past its own
    /// content. Pure-window instruments (the tone double) and sessions that
    /// have rung out report 0; a session whose instrument never silences
    /// reports `u64::MAX`. The transport twin reports what the host's plugin
    /// answered after each session window; every other instrument keeps the
    /// default 0.
    fn remaining_tail(&self) -> u64 {
        0
    }
}

/// The MIDI note number of A4; its frequency is 440 Hz by convention.
const A4: u8 = 69;
/// Concert pitch, Hz.
const A4_HZ: f64 = 440.0;
/// Headroom so two loud notes never clip before the channel mix scales them.
const VELOCITY_GAIN: f64 = 0.5;
/// Linear attack, seconds.
const ATTACK_SECS: f64 = 0.005;
/// Linear release, seconds.
const RELEASE_SECS: f64 = 0.01;
/// Concurrent-voice ceiling. Notes arrive sorted by start (the engine's midi
/// line sorts them), so the voice grant is deterministic: the first notes of
/// the window sound, the rest are silent.
const MAX_VOICES: usize = 32;

/// A minimal polyphonic tone instrument: a pure sine per note at the MIDI
/// pitch's equal-tempered frequency, amplitude from the (squared) velocity,
/// and a short linear attack/release so notes start and end without clicks.
/// Stateless — every render is a pure function of its arguments, so it is the
/// deterministic in-process double of the instrument boundary.
pub struct ToneInstrument;

impl ToneInstrument {
    pub fn new() -> Self {
        Self
    }
}

impl Default for ToneInstrument {
    fn default() -> Self {
        Self::new()
    }
}

/// Runs the `carma synth` process: connects to the daemon's midi socket
/// (the seam's `midi_socket_path`) and serves render windows. Stateless
/// window requests keep rendering through the same minimal tone voice the
/// in-process double uses, unchanged; a session command loads the named
/// `instruments[]` entry from the project document (a CLAP instrument) and
/// session windows render through it. One request per line in, one rendered
/// reply per line out; a closed connection (the daemon died) ends the
/// process cleanly.
pub fn serve(socket: &std::path::Path, config: &std::path::Path) -> Result<(), String> {
    use std::os::unix::net::UnixStream;

    let conn = UnixStream::connect(socket)
        .map_err(|e| format!("no midi socket on {}: {e}", socket.display()))?;
    serve_stream(conn, config)
}

/// Serves one connected midi socket ([`serve`] wires the process up to the
/// daemon's listener): the request/reply loop for both the stateless window
/// and the CLAP session protocols. Public so tests drive the loop over an
/// in-process socket pair; production callers use [`serve`].
pub fn serve_stream(
    mut conn: std::os::unix::net::UnixStream,
    config: &std::path::Path,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Write};

    let mut reader = BufReader::new(conn.try_clone().map_err(|e| e.to_string())?);
    let mut instrument = ToneInstrument::new();
    // The active plugin session, keyed by the instrument id it was started
    // for. Every `start` (re)loads its entry — a repeated start for the same
    // id is a restart, not a no-op — so a move-restart from the twin lands on
    // a genuinely fresh plugin instance.
    let mut session: Option<(String, Box<dyn host::Session>)> = None;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Err(e) => return Err(format!("reading the midi socket: {e}")),
            Ok(_) => {}
        }
        let request: wire::HostRequest = serde_json::from_str(line.trim())
            .map_err(|e| format!("the daemon sent a malformed request: {e}"))?;
        let reply = match request {
            wire::HostRequest::Stateless(request) => {
                let mut out = vec![0.0f32; request.frames.saturating_mul(CHANNELS)];
                instrument.render(&request.notes, request.position, &mut out);
                // The stateless window protocol carries no tail: the tone
                // double never rings past its content.
                wire::HostReply::Audio(wire::RenderReply {
                    audio: out,
                    tail: None,
                })
            }
            wire::HostRequest::SessionStart(wire::SessionCommand::Start {
                instrument: id,
                sample_rate,
            }) => {
                if sample_rate != SAMPLE_RATE {
                    wire::HostReply::Session(wire::SessionAnswer::Err {
                        error: format!("unsupported sample rate {sample_rate}"),
                    })
                } else {
                    // The format factory owns the instrument vocabulary: an
                    // entry the engine accepted planning resolves here, and a
                    // format without a backend (e.g. VST3) is refused here.
                    match start_session(config, &id) {
                        Ok(new_session) => {
                            session = Some((id, new_session));
                            wire::HostReply::Session(wire::SessionAnswer::Ok)
                        }
                        Err(error) => wire::HostReply::Session(wire::SessionAnswer::Err { error }),
                    }
                }
            }
            wire::HostRequest::Window(window) => match &mut session {
                // A session window for the active session renders through the
                // plugin. A plugin that fails mid-window is dead to this
                // session: drop it and answer a session error, which the
                // transport twin treats as a dead-session episode (silence
                // plus the daemon's one `error` announce).
                Some((_, active)) => {
                    let mut out = vec![0.0f32; window.window.frames.saturating_mul(CHANNELS)];
                    match active.render_window(
                        &window.window.notes,
                        window.window.position,
                        window.window.frames,
                        &mut out,
                    ) {
                        Ok(tail) => wire::HostReply::Audio(wire::RenderReply {
                            audio: out,
                            tail: Some(tail),
                        }),
                        Err(error) => {
                            session = None;
                            wire::HostReply::Session(wire::SessionAnswer::Err { error })
                        }
                    }
                }
                // A session window with no active session renders silence:
                // the session protocol never falls back to the tone double
                // (the stateless shape above is the only tone path). The
                // twin always starts the session first, so this only guards
                // a client that skipped the handshake.
                None => {
                    let out = vec![0.0f32; window.window.frames.saturating_mul(CHANNELS)];
                    // No session: silence, and no tail to carry.
                    wire::HostReply::Audio(wire::RenderReply {
                        audio: out,
                        tail: None,
                    })
                }
            },
        };
        let mut line = serde_json::to_string(&reply).map_err(|e| format!("encode reply: {e}"))?;
        line.push('\n');
        conn.write_all(line.as_bytes())
            .map_err(|e| format!("writing the midi socket: {e}"))?;
    }
}

/// Loads the plugin the project's `instruments[]` registry names `id`:
/// `entry.plugin` (when present) names the descriptor *inside* the library;
/// absent, the entry's first descriptor becomes the session's instrument. An
/// unknown id, an unknown plugin name, an entry whose format has no backend
/// or a plugin that fails to load is an `Err` naming the cause — never a
/// silent fallback to the tone double. The
/// dispatch is the host's format factory: `entry.format` picks the [`Session`]
/// implementation, so a later VST3 backend (or another) lands here as one
/// more arm, with no engine or wire change.
fn start_session(config: &std::path::Path, id: &str) -> Result<Box<dyn host::Session>, String> {
    let document = config::FileConfig::open(config)
        .map_err(|e| format!("cannot read the project for instrument {id}: {e}"))?;
    let entry = document
        .instruments()
        .into_iter()
        .find(|i| i.id.as_deref() == Some(id))
        .ok_or_else(|| format!("no instrument with id {id}"))?;
    let format = entry
        .format
        .as_deref()
        .ok_or_else(|| format!("instrument {id} has no format"))?;
    let path = entry
        .path
        .as_deref()
        .ok_or_else(|| format!("instrument {id} has no path"))?;
    match format {
        "clap" => Ok(Box::new(host::ClapSession::load(
            std::path::Path::new(path),
            entry.plugin.as_deref(),
        )?)),
        other => Err(format!("instrument {id} uses unsupported format {other}")),
    }
}

/// Loads a project-registered instrument as a synchronous offline
/// [`Instrument`]: `None` keeps the deterministic in-process tone double (a
/// track with no registry reference), while `Some(id)` resolves the project's
/// `instruments[]` entry through the same format factory the synth host
/// process serves and runs one stateful session on its own worker thread.
/// Windows render in arrival order and the plugin's remaining tail report is
/// carried back, so a tail-emitting plugin rings out past its note content.
/// Load errors name the unknown entry, unsupported format or activation
/// failure — never a silent fallback to the tone double.
pub fn offline_instrument(
    config: &std::path::Path,
    instrument: Option<&str>,
) -> Result<Box<dyn Instrument>, String> {
    let Some(id) = instrument else {
        return Ok(Box::new(ToneInstrument::new()));
    };
    let (req_tx, req_rx) = std::sync::mpsc::channel::<OfflineRequest>();
    let (rep_tx, rep_rx) = std::sync::mpsc::channel::<Result<(Vec<f32>, u64), String>>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let worker_config = config.to_path_buf();
    let worker_id = id.to_string();
    let join = std::thread::Builder::new()
        .name("carma-offline-instrument".into())
        .spawn(move || {
            let mut session = match start_session(&worker_config, &worker_id) {
                Ok(session) => {
                    let _ = ready_tx.send(Ok(()));
                    session
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            while let Ok(request) = req_rx.recv() {
                let mut out = vec![0.0f32; request.frames * CHANNELS];
                let reply = session
                    .render_window(&request.notes, request.position, request.frames, &mut out)
                    .map(|tail| (out, tail));
                if rep_tx.send(reply).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| format!("offline instrument thread for {id}: {e}"))?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(Box::new(OfflineInstrument {
            tx: Some(req_tx),
            rx: rep_rx,
            join: Some(join),
            last_tail: 0,
        })),
        Ok(Err(error)) => {
            let _ = join.join();
            Err(error)
        }
        Err(_) => {
            let _ = join.join();
            Err(format!("offline instrument {id} exited before loading"))
        }
    }
}

/// One window request to the offline instrument's worker thread.
struct OfflineRequest {
    notes: Vec<TimedNote>,
    position: u64,
    frames: usize,
}

/// The synchronous [`Instrument`] handle over an offline session thread: the
/// worker owns the non-Send CLAP instance, while this handle stays `Send` like
/// every other midi seam instrument. A worker or plugin failure mid-render
/// yields silence, matching the live transport's dead-host behavior.
struct OfflineInstrument {
    tx: Option<std::sync::mpsc::Sender<OfflineRequest>>,
    rx: std::sync::mpsc::Receiver<Result<(Vec<f32>, u64), String>>,
    join: Option<std::thread::JoinHandle<()>>,
    last_tail: u64,
}

impl Drop for OfflineInstrument {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Instrument for OfflineInstrument {
    fn render(&mut self, notes: &[TimedNote], position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            self.last_tail = 0;
            return;
        }
        let request = OfflineRequest {
            notes: notes.to_vec(),
            position,
            frames,
        };
        let reply = self
            .tx
            .as_ref()
            .and_then(|tx| tx.send(request).ok())
            .and_then(|_| self.rx.recv().ok());
        match reply {
            Some(Ok((audio, tail))) if audio.len() == out.len() => {
                out.copy_from_slice(&audio);
                self.last_tail = tail;
            }
            _ => {
                out.fill(0.0);
                self.last_tail = 0;
            }
        }
    }

    fn remaining_tail(&self) -> u64 {
        self.last_tail
    }
}

impl Instrument for ToneInstrument {
    fn render(&mut self, notes: &[TimedNote], position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        if frames == 0 || notes.is_empty() {
            return;
        }
        let window_end = position.saturating_add(frames as u64);
        // The notes are pre-sorted by start; voices are granted in that order,
        // so the voice ceiling is deterministic.
        let mut voices = 0usize;
        for note in notes {
            let start = note.start;
            let end = start.saturating_add(note.gate.max(1));
            let first = start.max(position);
            let last = end.min(window_end);
            if first >= last {
                continue;
            }
            if voices >= MAX_VOICES {
                break;
            }
            voices += 1;
            self.render_note(note, first, last, position, out);
        }
    }
}

impl ToneInstrument {
    /// Equal-tempered frequency of a MIDI note number: A4 (69) is 440 Hz.
    fn frequency(pitch: u8) -> f64 {
        A4_HZ * 2f64.powf((i32::from(pitch) - i32::from(A4)) as f64 / 12.0)
    }

    /// Adds one note's contribution over its overlap `[first, last)` with the
    /// window `[position, position + frames)` into `out`. The envelope is a
    /// linear attack and release over the note's own span, so a window that
    /// splits a note still renders its slice of the same shape.
    fn render_note(&self, note: &TimedNote, first: u64, last: u64, position: u64, out: &mut [f32]) {
        let gate = note.gate.max(1) as f64;
        let attack_len = (ATTACK_SECS * f64::from(SAMPLE_RATE)).min(gate);
        let release_len = (RELEASE_SECS * f64::from(SAMPLE_RATE)).min(gate);
        let freq = Self::frequency(note.pitch);
        let amp = VELOCITY_GAIN * (f64::from(note.velocity) / 127.0).powi(2);
        let two_pi_f = std::f64::consts::TAU * freq;
        let sr = f64::from(SAMPLE_RATE);
        for frame in first..last {
            let n = (frame - note.start) as f64;
            let env = ((n / attack_len).min(1.0) * ((gate - n) / release_len).min(1.0)).max(0.0);
            let s = (amp * env * (two_pi_f * n / sr).sin()) as f32;
            let i = ((frame - position) as usize) * CHANNELS;
            out[i] += s;
            out[i + 1] += s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(notes: &[TimedNote], position: u64, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * CHANNELS];
        let mut inst = ToneInstrument::new();
        inst.render(notes, position, &mut out);
        out
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0f32, |a, s| a.max(s.abs()))
    }

    #[test]
    fn a_note_sounds_only_inside_its_gate() {
        let notes = [TimedNote {
            pitch: 60,
            velocity: 100,
            start: 48_000,
            gate: 24_000,
        }];
        // Silence long before the note and after its gate.
        assert_eq!(peak(&window(&notes, 0, 1024)), 0.0);
        assert_eq!(peak(&window(&notes, 96_000, 1024)), 0.0);
        // A window starting exactly at the note's first frame carries tone.
        let at = window(&notes, 48_000, 1024);
        assert!(peak(&at) > 0.01, "the first window of the note must sound");
    }

    #[test]
    fn velocity_and_pitch_scale_the_tone() {
        let loud = [TimedNote {
            pitch: 60,
            velocity: 100,
            start: 0,
            gate: 48_000,
        }];
        let quiet = [TimedNote {
            pitch: 60,
            velocity: 50,
            start: 0,
            gate: 48_000,
        }];
        let high = [TimedNote {
            pitch: 72,
            velocity: 100,
            start: 0,
            gate: 48_000,
        }];
        let a = peak(&window(&loud, 1000, 4800));
        let b = peak(&window(&quiet, 1000, 4800));
        let c = peak(&window(&high, 1000, 4800));
        // Velocity squared: 100^2 vs 50^2 = 4x the amplitude.
        assert!((a / b - 4.0).abs() < 0.2, "loud/quiet ratio {:.3}", a / b);
        // An octave up is a different pitch, so the samples differ.
        let low = window(&loud, 1000, 4800);
        let up = window(&high, 1000, 4800);
        assert_ne!(low, up);
        assert!(c > 0.01);
    }

    #[test]
    fn polyphony_sums_and_the_envelope_returns_to_silence() {
        let notes = [
            TimedNote {
                pitch: 60,
                velocity: 100,
                start: 0,
                gate: 48_000,
            },
            TimedNote {
                pitch: 64,
                velocity: 80,
                start: 12_000,
                gate: 24_000,
            },
        ];
        // Two notes overlap in one window: the peak is the sum of both tones.
        let both = window(&notes, 10_000, 1024);
        let only_first = window(&[notes[0]], 10_000, 1024);
        let only_second = window(&[notes[1]], 10_000, 1024);
        let summed = peak(&only_first) + peak(&only_second);
        assert!(
            (peak(&both) - summed).abs() < 0.05,
            "window peak {:.4} vs sum {:.4}",
            peak(&both),
            summed
        );
        // The release ramps the tail of a note down (the window at the very
        // end of the first note's gate is quieter than its attack), and once
        // every gate elapses the windows are exactly silent.
        let early = window(&notes, 1_000, 4_800);
        let late = window(&notes, 47_700, 1_024);
        let after = window(&notes, 90_000, 1_024);
        assert!(peak(&after) == 0.0, "no note sounds past every gate");
        assert!(peak(&late) > 0.0, "the note still sounds at its gate's end");
        assert!(
            peak(&late) < peak(&early) * 0.9,
            "the release must ramp the tail down: {:.4} vs {:.4}",
            peak(&late),
            peak(&early)
        );
    }
}
