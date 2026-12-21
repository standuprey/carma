//! Composition root: wires the fake source, the frame clock and the WAV
//! recorder behind the `interfaces::Engine` facade. This is the only crate that
//! knows how the modules fit together; nothing outside it reaches into the
//! concrete clock/audio-io/recorder types. It also owns signal handling: the
//! Ctrl-C handler that ends a recording lives here.
//!
//! The crate is split into thin modules:
//!
//! - [`device`](device) — construction and device discovery.
//! - [`route`](route) — port id → device routing.
//! - [`plan`](plan) — session planning from a project file.
//! - [`runtime`](runtime) — the record/metronome/playback session workers.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use interfaces::{
    AudioSource, Clock, Engine, EngineError, EngineStatus, OutputSink, PlaybackSource, Recorder,
    RecorderError, CHANNELS, QUANTUM, SAMPLE_RATE,
};

mod device;
mod live;
mod midi;
mod offline;
mod plan;
mod route;
mod runtime;

pub use offline::OfflineRender;

/// Builds the recorder backing one take (defaults to a real WAV file);
/// injectable so tests can substitute failing recorders.
pub(crate) type RecorderFactory =
    Box<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send>;

/// The concrete, wired engine.
pub struct CarmaEngine {
    pub(crate) source: Arc<Mutex<Box<dyn AudioSource + Send>>>,
    pub(crate) clock: Arc<Mutex<clock::FrameClock>>,
    pub(crate) recorder: Arc<Mutex<Option<Box<dyn Recorder + Send>>>>,
    pub(crate) recorder_factory: RecorderFactory,
    /// Rendered lines placed on the playback timeline, mixed into the sink
    /// during a take (the metronome click is the first one; audio-file and
    /// MIDI playback are later lines).
    pub(crate) playback: Arc<Mutex<Vec<Box<dyn PlaybackSource + Send>>>>,
    /// Output sink every rendered line is played to.
    pub(crate) sink: Arc<Mutex<Box<dyn OutputSink + Send>>>,
    /// Set by the record worker when a push fails; surfaced by [`Engine::stop`].
    pub(crate) write_error: Arc<Mutex<Option<RecorderError>>>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) frames: Arc<AtomicU64>,
    pub(crate) recording: Arc<AtomicBool>,
    /// Set once the record worker starts pushing captured frames to the
    /// recorder: false through the count-off pre-roll, true from the take's
    /// first recorded frame (a take without a pre-roll, `recording_offset`
    /// 0, starts with it true). Lets a supervisor or status tell count-off
    /// from recording without re-deriving it from the session clock.
    pub(crate) capture_started: Arc<AtomicBool>,
    /// Set while a [`CarmaEngine::run_playback`] session runs; a take and a
    /// playback session never run on the same engine at once.
    pub(crate) playing: Arc<AtomicBool>,
    /// Set while a playing session is paused: the playback worker stops
    /// rendering and advancing the clock but stays alive, so a resume
    /// continues from the frozen position. Only meaningful while `playing`.
    pub(crate) paused: Arc<AtomicBool>,
    pub(crate) handle: Option<std::thread::JoinHandle<()>>,
    /// The document's enabled loop sections for the current playback session
    /// (empty for takes and for playback sessions without `playback.loops`).
    /// The playback worker folds its render windows against them, and
    /// [`CarmaEngine::session_frames`] reports the cycling position while one
    /// is active. Set by [`CarmaEngine::set_loop_sections`] before
    /// [`CarmaEngine::run_playback`], never by the record path.
    pub(crate) loop_sections: Arc<Mutex<Vec<playback::LoopSection>>>,
    /// Initial timeline frame where the next `run_playback` session starts
    /// (`playback.start.audio` resolved to frames; 0 by default).
    pub(crate) playback_start: u64,
    /// The render origin of the live playback worker: each rendered window
    /// sits at `playback_base + rendered`. Reset to `playback_start` when a
    /// session starts; [`CarmaEngine::jump_playback`] rebases it so a `move`
    /// while playing continues the clock from the moved frame. Reads/writes
    /// are atomic (the worker loads it every window; `jump_playback` stores a
    /// new origin), so a move snaps position within one quantum.
    pub(crate) playback_base: Arc<AtomicU64>,
    /// The frame count the live playback worker has advanced since the session
    /// started (unaffected by a move's rebase), so a jump can compute a new
    /// `playback_base` that lands the next rendered window on the target frame.
    pub(crate) playback_rendered: Arc<AtomicU64>,
    /// The live metronome line of the active take, shared with the click
    /// renderer on the playback timeline through [`SharedClickLine`]. A live
    /// tempo/meter rebase ([`CarmaEngine::apply_tempo_meter`]) swaps its
    /// contents at a quantum boundary. `None` for playback sessions and for
    /// takes with the metronome disabled (no click to re-grid).
    pub(crate) metronome_line: Option<Arc<Mutex<metronome::ClickLine>>>,
    /// The document a running session was planned from and the kind of session
    /// it is, so a live `config` edit (or `reload`) can re-plan the active
    /// session's playback timeline from the updated document. Set by
    /// `plan_record`/`plan_playback`; `None` for engines never planned from a
    /// project file (bare `CarmaEngine::new`, standalone metronome).
    pub(crate) plan_source: Option<(PathBuf, SessionMode)>,
    /// The output port id the session's sink is wired to: the clip route for
    /// a take with clips and for playback sessions, else the metronome port
    /// for a clipless take. A live re-plan swaps the sink when the rebuilt
    /// document routes the session to a different port (drain-then-swap at a
    /// quantum boundary) and this id follows the new route. `None` for
    /// engines without an output sink (a bare engine, or a clipless take
    /// with the metronome off).
    pub(crate) wired_output_port: Option<String>,
    /// Whether a session was planned against the fake device surface (the
    /// `CARMA_CAPTURE=fake` test hook). A live sink swap in
    /// [`CarmaEngine::replan_session`] rebuilds the same kind of sink
    /// (`FakeOutputSink` vs `PipeWireOutputSink`) the plan-time route opened.
    pub(crate) fake: bool,
    /// Whether the take captures a fake monitor source backed by the same
    /// per-plan sink stream. The record worker renders and plays each block
    /// before reading that source, so the shared fake stream already holds
    /// the block the monitor reads (a hardware/monitor capture keeps the
    /// normal read-before-render order).
    pub(crate) fake_monitor: bool,
    /// The shared fake device surface of a fake monitor take. Kept on the
    /// engine so a live sink swap rebuilds its sink against the same surface
    /// the monitor source reads instead of opening an unshared sink.
    pub(crate) fake_surface: Option<Arc<audio_io::FakeSurface>>,
    /// The midi transport link of a real run: when present, midi lines render
    /// through the `carma synth` process over the audio/midi seam instead of
    /// the in-process tone double. Set by the plans that received it from the
    /// daemon; `None` for fake runs and bare engines (the in-process double).
    pub(crate) midi_link: Option<Arc<audio_io::MidiLink>>,
    /// Frames of capture discarded before recording starts (the count-off
    /// pre-roll). Clicks still play to the sink across this window.
    pub(crate) recording_offset: u64,
    /// The output path the running take records to, so an aborted take
    /// ([`CarmaEngine::abort_take`]) can remove the partially-created file.
    /// `None` while no take is recording.
    pub(crate) out_path: Option<PathBuf>,
    /// The live automation state of a playback session: the grid / episode /
    /// per-clip mix shape so `send autom` during `send play` applies live at
    /// a quantum boundary and an armed stop can merge the gathered episode.
    /// Takes never capture automation, so only playback sessions hold one.
    /// `None` for engines without a planned playback session.
    pub(crate) playback_live: Option<live::LiveSession>,
    /// Whether the planned take is a notes-only take: it has no capture port
    /// and writes no WAV — the record worker advances the session clock and
    /// renders the monitor bed only (the camera for the `note` episode).
    pub(crate) notes_only: bool,
    /// The target track id of a notes-only take, whose own clips are muted in
    /// the take bed (they are the recorded-over content, replaced by the
    /// pushed notes). `None` for audio takes and playback sessions.
    pub(crate) midi_take_target: Option<String>,
    /// The target track id of a recording take that appends its captured clip
    /// to an audio track at stop (`send record --track <audio-id>`), whose
    /// own clips are muted in the take bed (they are the recorded-over
    /// content; the stop appends the take's clip to this track). `None` for
    /// plain audio takes, notes-only takes and playback sessions.
    pub(crate) audio_take_target: Option<String>,
    /// The pushed-note episode of a notes-only take: completed notes plus
    /// the pending on→off pairings, shared with the live monitor line. `None`
    /// outside a notes-only take.
    pub(crate) midi_take: Option<Arc<Mutex<midi::MidiTakeState>>>,
}

/// What kind of session a re-plan targets: its playback timeline is rebuilt
/// from the document the same way the original plan was (clips + loop
/// sections for a playback session, the click + clip bed for a take).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionMode {
    Playback,
    Take,
}

/// A fully-resolved project take ready to record: the wired engine plus the
/// metadata the CLI needs to place the output and drive the live per-beat
/// indicator.
pub struct ProjectRecord {
    pub engine: CarmaEngine,
    pub out_path: PathBuf,
    pub input_port_name: String,
    /// The metronome click line when the metronome is enabled, driving the
    /// live per-beat indicator (`None` when disabled, so no dots are printed).
    pub line: Option<metronome::ClickLine>,
}

/// A standalone metronome run ready to play: the wired engine (its sink is
/// either the resolved output device or, in fake mode, the fake sink) plus the
/// concrete click line for the CLI to drive the per-beat indicator and the
/// tempo/numerator it needs.
pub struct MetronomePlan {
    pub engine: CarmaEngine,
    pub line: metronome::ClickLine,
}

/// A fully-resolved `send play` session: the wired engine (its sink is the
/// device every clip line routes to, or the fake sink in fake mode) plus the
/// lines to run with [`CarmaEngine::run_playback`].
pub struct PlaybackPlan {
    pub engine: CarmaEngine,
    pub lines: Vec<Box<dyn PlaybackSource + Send>>,
}

/// A fully-resolved notes-only take: the wired engine (its sink follows the
/// bed's single output route — the monitor the pushed notes sound through)
/// plus the target track id the take merges into at stop.
pub struct ProjectMidiTake {
    pub engine: CarmaEngine,
    pub track_id: String,
}

/// One take bed build: the monitor lines plus the single output port they all
/// route to, so the caller can wire the sink (and a live replan resolve a
/// sink swap).
pub(crate) struct TakeBed {
    pub(crate) lines: Vec<Box<dyn PlaybackSource + Send>>,
    pub(crate) output_port: Option<String>,
}

impl Default for CarmaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine for CarmaEngine {
    fn start(&mut self, out_path: &Path) -> Result<(), EngineError> {
        if self.recording.load(Ordering::Acquire) {
            return Err(EngineError::Start("already recording".into()));
        }
        // Every audio take opens its WAV recorder before the worker runs; a
        // notes-only take skips it — the take writes no WAV, so the recorder
        // stays parked and the worker only advances the session clock and
        // renders the monitor bed.
        match self.notes_only {
            true => {
                self.recorder.lock().unwrap().take();
            }
            false => {
                let recorder = (self.recorder_factory)(out_path)
                    .map_err(|e| EngineError::Start(e.to_string()))?;
                *self.recorder.lock().unwrap() = Some(recorder);
            }
        }
        self.write_error.lock().unwrap().take();
        self.clock.lock().unwrap().reset();
        self.frames.store(0, Ordering::Relaxed);
        // A take with no count-off starts capturing immediately; one with a
        // pre-roll stays in the count-off state until the worker reaches the
        // offset. The worker keeps the flag current from then on.
        self.capture_started
            .store(self.recording_offset == 0, Ordering::Release);
        // A notes-only take never creates an output file, so an abort has no
        // partial file to remove.
        self.out_path = if self.notes_only {
            None
        } else {
            Some(out_path.to_path_buf())
        };

        self.stop.store(false, Ordering::Release);
        self.recording.store(true, Ordering::Release);

        let source = Arc::clone(&self.source);
        let clock = Arc::clone(&self.clock);
        let recorder = Arc::clone(&self.recorder);
        let write_error = Arc::clone(&self.write_error);
        let stop = Arc::clone(&self.stop);
        let frames = Arc::clone(&self.frames);
        let playback = Arc::clone(&self.playback);
        let sink = Arc::clone(&self.sink);
        let capture_flag = Arc::clone(&self.capture_started);
        let recording_offset = self.recording_offset;
        let fake_monitor = self.fake_monitor;

        let handle = std::thread::spawn(move || {
            let mut buf = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut mix = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut scratch = vec![0.0f32; QUANTUM as usize * CHANNELS];
            // Render one playback window and play it to the current sink under
            // the same lock pair `replan_session` uses (playback then sink): a
            // live sink swap serializes against in-flight windows, so the
            // take's last rendered window drains to the current sink before
            // the swap. Shared by the read-first and fake-monitor play-first
            // orders.
            let play_window = |n_us: usize, t0: u64, mix: &mut [f32], scratch: &mut [f32]| {
                let mut lines = playback.lock().unwrap();
                if !lines.is_empty() {
                    let (mix, scratch) =
                        (&mut mix[..n_us * CHANNELS], &mut scratch[..n_us * CHANNELS]);
                    runtime::render_lines_window(&mut lines, &[], t0, mix, scratch);
                    sink.lock().unwrap().play(mix);
                }
            };
            // Recording begins once the count-off pre-roll (offset_frames) has
            // passed; until then input is drained so the source keeps flowing
            // and the click still plays to the sink, but nothing enters the WAV.
            let mut capture_started = recording_offset == 0;
            let paced_start = std::time::Instant::now();
            let mut paced_frames = 0u64;
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let (n_us, t0) = if fake_monitor {
                    // Wall-clock pace the fake monitor take, render/play the
                    // take bed into the shared fake sink stream first, then
                    // read the same block from the monitor tap.
                    let target = (paced_start.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
                    if target <= paced_frames {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
                    }
                    let n_us = (target - paced_frames).min(QUANTUM as u64) as usize;
                    let t0 = clock.lock().unwrap().now();
                    play_window(n_us, t0, &mut mix, &mut scratch);
                    let got = source.lock().unwrap().read(&mut buf[..n_us * CHANNELS]);
                    debug_assert_eq!(got, n_us, "fake monitor tap must fill the block");
                    paced_frames = paced_frames.wrapping_add(n_us as u64);
                    (n_us, t0)
                } else {
                    let n = source.lock().unwrap().read(&mut buf);
                    if n == 0 {
                        // Paced source: no frames due yet; retry shortly.
                        continue;
                    }
                    (n as usize, clock.lock().unwrap().now())
                };
                let n = n_us as u64;
                let t1 = t0.saturating_add(n);
                clock.lock().unwrap().advance(n);
                let capture_skip = if capture_started {
                    Some(0usize)
                } else if t1 > recording_offset {
                    // Split a block that straddles `recording_offset` so take
                    // frame 0 lands sample-accurately on `recording_offset`
                    // (matching `TakeClipLine`'s count-off split). The shared
                    // flag flips at the same moment the local one does, so a
                    // supervisor observing the flag sees count-off exactly
                    // until take frame 0, never a frame late.
                    capture_started = true;
                    capture_flag.store(true, Ordering::Release);
                    Some(recording_offset.saturating_sub(t0) as usize)
                } else {
                    None
                };
                if let Some(skip) = capture_skip {
                    let keep = n_us - skip;
                    if keep > 0 {
                        let chunk = &buf[skip * CHANNELS..n_us * CHANNELS];
                        match recorder.lock().unwrap().as_mut().map(|r| r.push(chunk)) {
                            Some(Ok(())) => {
                                frames.fetch_add(keep as u64, Ordering::Relaxed);
                            }
                            Some(Err(e)) => {
                                // Stop capturing on a write error and remember it so
                                // `stop` can surface it after finalizing the take.
                                *write_error.lock().unwrap() = Some(e);
                                break;
                            }
                            // A parked recorder (`None`) means the take
                            // finished without persisting audio; the session
                            // clock already advanced.
                            None => {}
                        }
                    }
                }
                // The output sink carries only the rendered playback lines (the
                // metronome click + clip bed); the live capture never reaches
                // the output — the performer uses the device's direct
                // monitoring for zero-latency pass-through. The click never
                // enters the recorder. A fake monitor take already played this
                // window above so its shared sink stream fed the monitor read.
                if !fake_monitor {
                    play_window(n_us, t0, &mut mix, &mut scratch);
                }
            }
        });
        self.handle = Some(handle);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), EngineError> {
        if !self.recording.load(Ordering::Acquire) {
            return Ok(());
        }
        self.stop.store(true, Ordering::Release);

        // Join the worker regardless of outcome so finalize always runs below.
        // A panicked worker must not skip WAV finalization.
        let mut problems = Vec::new();
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                problems.push("record thread panicked".to_string());
            }
        }

        // Recover a poisoned lock: if the worker panicked while holding it, we
        // still take and finalize the recorder so the file is left valid.
        let recorder = self
            .recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut r) = recorder {
            self.frames.store(r.frames_written(), Ordering::Relaxed);
            if let Err(e) = r.finalize() {
                problems.push(format!("finalize failed: {e}"));
            }
        }

        self.recording.store(false, Ordering::Release);
        self.capture_started.store(false, Ordering::Release);
        self.out_path.take();

        // Surface a take that ended on a write error: the partial file is
        // finalized above, but the caller must learn the take did not complete.
        if let Some(err) = self.write_error.lock().unwrap().take() {
            let cause = match err {
                RecorderError::DiskFull(_) => "disk full",
                _ => "write error",
            };
            let frames_written = self.frames.load(Ordering::Relaxed);
            problems.push(format!(
                "{cause}: recording stopped, wrote {frames_written} frames"
            ));
        }

        if problems.is_empty() {
            Ok(())
        } else {
            Err(EngineError::Stop(problems.join("; ")))
        }
    }

    fn status(&self) -> EngineStatus {
        EngineStatus {
            recording: self.recording.load(Ordering::Acquire),
            written_frames: self.frames.load(Ordering::Relaxed),
        }
    }
}

impl CarmaEngine {
    /// Starts a planned notes-only take: like [`Engine::start`] but for the
    /// no-WAV shape — the recorder stays parked, so the worker advances the
    /// session clock and renders the monitor bed only. The take's pushed
    /// notes are accepted from the moment the clock runs.
    pub fn start_midi_take(&mut self) -> Result<(), EngineError> {
        self.start(Path::new(""))
    }

    /// Aborts the running take without finalizing its output: the record
    /// worker stops, the open recorder is dropped unpatched, and the
    /// partially-created output file is removed, so an aborted take leaves
    /// **no WAV file** on disk. Intended for a take still inside its count-off
    /// pre-roll (nothing was captured yet); an abort mid-take discards the
    /// frames recorded so far on purpose. A no-op (with no error) when no
    /// take is recording. The take is abandoned in every case; an error is
    /// returned only when the partial file could not be removed.
    pub fn abort_take(&mut self) -> Result<(), EngineError> {
        if !self.recording.load(Ordering::Acquire) {
            return Ok(());
        }
        self.stop.store(true, Ordering::Release);

        // Join the worker regardless of outcome: the recorder is dropped
        // below, so a panicked worker must not leave it running.
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }

        // Drop the recorder without calling `finalize`: an aborted take must
        // not leave a header-patched WAV, only whatever partial bytes were
        // written (removed below). A poisoned lock is recovered so the file
        // handle still closes.
        drop(
            self.recorder
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
        self.write_error.lock().unwrap().take();
        self.frames.store(0, Ordering::Relaxed);
        self.recording.store(false, Ordering::Release);
        self.capture_started.store(false, Ordering::Release);

        // Remove the partial file, so the abort leaves no take on disk. An
        // already-gone file is fine (the recorder may have failed at open);
        // any other removal failure is surfaced, the take is still abandoned.
        if let Some(path) = self.out_path.take() {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(EngineError::Stop(format!("aborted take cleanup: {e}")));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
