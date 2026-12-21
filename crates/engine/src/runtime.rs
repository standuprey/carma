//! Running sessions on a wired engine: the take/metronome record workers and
//! the playback worker, plus the small accessors the daemon and the CLI drive
//! live status from (`session_frames`, `sink_frames_played`, `write_error`).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex};

use interfaces::{
    Clock, Engine, EngineError, MeterChange, PlaybackSource, TempoChange, CHANNELS, QUANTUM,
    SAMPLE_RATE,
};
use metronome::ClickLine;

use crate::{CarmaEngine, SessionMode};

/// The fade-out a paused playback session renders before freezing: 0.05 s at
/// the session sample rate, so the sound soft-stops instead of clicking. The
/// session clock advances through the fade, and only then does the session
/// truly freeze. Takes keep their hard stop — the take WAV is untouched.
const PAUSE_FADE_FRAMES: u64 = (0.05 * SAMPLE_RATE as f64) as u64;

/// The live metronome line as a playback source: renders from an engine-shared
/// `Arc` handle, so a tempo/meter rebase swaps the grid atomically at a quantum
/// window boundary without touching the take's playback timeline, and every
/// later render (record or playback) observes the new grid. Mirrors
/// `metronome::ClickLine`, whose `render` is read-only across the guard.
pub(crate) struct SharedClickLine {
    line: Arc<Mutex<ClickLine>>,
}

impl SharedClickLine {
    pub(crate) fn new(line: Arc<Mutex<ClickLine>>) -> Self {
        Self { line }
    }
}

impl PlaybackSource for SharedClickLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        self.line.lock().unwrap().render(position, out);
    }
}

/// Shared quantum mixer: renders every `PlaybackSource` in `lines` for window
/// `[position, position + mix.len() / CHANNELS)`, splitting seamlessly across
/// any active `sections` boundaries and summing into `mix`. Used by both live
/// record/playback workers and deterministic offline rendering.
pub(crate) fn render_lines_window(
    lines: &mut [Box<dyn PlaybackSource + Send>],
    sections: &[playback::LoopSection],
    position: u64,
    mix: &mut [f32],
    scratch: &mut [f32],
) {
    mix.fill(0.0);
    if lines.is_empty() || mix.len() < CHANNELS {
        return;
    }
    let frames = mix.len() / CHANNELS;
    let window_end = position.wrapping_add(frames as u64);
    let mut w = position;
    while w < window_end {
        let (fold, chunk_end) = playback::fold_window(sections, w, window_end);
        let c = (chunk_end - w) as usize;
        let out_first = (w - position) as usize * CHANNELS;
        let chunk = &mut mix[out_first..out_first + c * CHANNELS];
        for line in lines.iter_mut() {
            scratch[..c * CHANNELS].fill(0.0);
            line.render(fold.unwrap_or(w), &mut scratch[..c * CHANNELS]);
            for (m, s) in chunk.iter_mut().zip(scratch[..c * CHANNELS].iter()) {
                *m += s;
            }
        }
        w = chunk_end;
    }
}

/// The rebuilt playback timeline and its route, returned by
/// [`CarmaEngine::rebuild_playback_lines`]: the lines to swap in and the
/// output port they route to (so a possible sink swap resolves), matching
/// what a fresh `plan_playback` produces.
struct RebuiltPlayback {
    lines: Vec<Box<dyn PlaybackSource + Send>>,
    output_port: Option<String>,
}

impl CarmaEngine {
    /// Registers a rendered line (e.g. the metronome click) on the playback
    /// timeline: during a take it is mixed into the output sink at its
    /// sample-accurate clock positions, independent of what is recorded.
    pub fn add_playback(&mut self, line: Box<dyn PlaybackSource + Send>) {
        self.playback.lock().unwrap().push(line);
    }

    /// Total frames the output sink has accepted so far; lets callers and
    /// tests confirm rendered audio reached the playback path.
    pub fn sink_frames_played(&self) -> u64 {
        self.sink.lock().unwrap().frames_played()
    }

    /// Frames the session clock has advanced since the take or playback
    /// session started, count-off pre-roll included: the clock runs from the
    /// moment `start` begins, through the pre-roll window and the take itself.
    /// Zero until a session starts. During a playback session an active loop
    /// section folds the reported value into the section's cycling range
    /// (`start..end`), so status and `position` events show the wrapped
    /// position; takes stay linear (they never set loop sections).
    pub fn session_frames(&self) -> u64 {
        let now = self.clock.lock().unwrap().now();
        let sections = self.loop_sections.lock().unwrap();
        playback::folded_position(&sections, now).unwrap_or(now)
    }

    /// Sets the loop sections the next [`CarmaEngine::run_playback`] session
    /// renders against (resolved and validated by `plan_playback`; the record
    /// path never calls this, so takes stay linear). Replaces the previous
    /// session's sections.
    pub fn set_loop_sections(&mut self, sections: Vec<playback::LoopSection>) {
        *self.loop_sections.lock().unwrap() = sections;
    }

    /// Sets the starting timeline frame for the next [`CarmaEngine::run_playback`]
    /// session (`playback.start.audio` resolved to frames).
    pub fn set_playback_start(&mut self, frame: u64) {
        self.playback_start = frame;
    }

    /// Deterministically renders one window of the engine's registered playback
    /// lines and loop sections at `position` into `out` (without wall-clock
    /// pacing or opening hardware devices), sharing the exact mixer path used
    /// by live playback and record sessions.
    pub fn render_quantum(&mut self, position: u64, out: &mut [f32]) {
        let sections = self.loop_sections.lock().unwrap().clone();
        let mut lines = self.playback.lock().unwrap();
        let mut scratch = vec![0.0f32; out.len()];
        render_lines_window(&mut lines, &sections, position, out, &mut scratch);
    }

    /// Number of lines currently on the engine's playback timeline. Lets the
    /// daemon observe a live re-plan removed or added clip lines.
    pub fn playback_line_count(&self) -> usize {
        self.playback.lock().unwrap().len()
    }

    /// A copy of the loop sections the running session renders against (empty
    /// for takes and sessions without `playback.loops`). Lets the daemon
    /// observe a live re-plan adopted a new loop region.
    pub fn loop_sections_copy(&self) -> Vec<playback::LoopSection> {
        self.loop_sections.lock().unwrap().clone()
    }

    /// The output port id the session's sink is currently wired to (the
    /// port a live re-plan swapped it to, or the value planned originally).
    /// Lets the daemon observe a live sink swap adopted the new route.
    pub fn wired_output_port(&self) -> Option<String> {
        self.wired_output_port.clone()
    }

    /// The count-off pre-roll window of the planned take: the frames of
    /// capture discarded before recording starts (`recording_offset`). Lets
    /// the daemon tell count-off from recording without deriving it from the
    /// session clock.
    pub fn recording_offset(&self) -> u64 {
        self.recording_offset
    }

    /// Whether the running take has reached its capture offset and started
    /// writing captured frames to the recorder: false through the count-off
    /// pre-roll, true from the take's first recorded frame, and always true
    /// for a take without a pre-roll (`recording_offset` 0). Lets the daemon
    /// report `count-off` vs `recording` in status and state events.
    pub fn capture_started(&self) -> bool {
        self.capture_started.load(Ordering::Acquire)
    }

    /// The write error the current take stopped on, if the record worker ended
    /// on one (e.g. disk full mid-take) before `stop` was called. Lets a
    /// supervisor surface the failure and finalize without waiting for `stop`.
    pub fn write_error(&self) -> Option<String> {
        self.write_error
            .lock()
            .unwrap()
            .as_ref()
            .map(|e| e.to_string())
    }

    /// Re-grids the active take's metronome click against a new document
    /// `tempo`/`meter` map, applied from the next quantum window: the swap
    /// writes the shared line the renderer holds, so whichever window first
    /// renders after the call carries the new grid. Anchors at the currently
    /// sounding beat ([`ClickLine::rebased_from`]), so played beats keep their
    /// frames and no click is doubled or skipped. A no-op (with no error) when
    /// the session has no click line — a playback session or a take with the
    /// metronome disabled; errors on a malformed new map, leaving the old grid
    /// playing.
    pub fn apply_tempo_meter(
        &mut self,
        tempo: &[TempoChange],
        meter: &[MeterChange],
    ) -> Result<(), String> {
        let at_frame = self.clock.lock().unwrap().now();
        if let Some(arc) = &self.metronome_line {
            let mut line = arc.lock().unwrap();
            *line = line.rebased_from(tempo, meter, at_frame)?;
        }
        // Takes never capture automation, so there is no live grid to rebase
        // alongside the click; playback session conversion uses the linear
        // session clock, never a re-grid.
        Ok(())
    }

    /// Re-plans an active session's playback timeline from the document a
    /// running session was planned from, applied from the next render window:
    /// the swap replaces the shared timeline the workers lock each window, so
    /// whichever window first renders after the call carries the new plan. A
    /// playback session rebuilds its clip lines and loop sections; a take
    /// rebuilds its click + clip bed (its live metronome line handle is kept,
    /// so a tempo/meter rebase still works). A removed clip stops at the
    /// boundary, a loop-end edit adopts the new region, a gain change is
    /// audible in the next quantum, and a rebuilt clip route differently
    /// ported than the wired sink drains in-flight quanta to the current sink
    /// then swaps the sink box at the same window boundary (no gap). No-op
    /// (with no error) with no session plan; errors on a malformed document or
    /// an unresolvable new route, leaving the old plan and sink playing.
    pub fn replan_session(&mut self) -> Result<(), String> {
        let Some((path, mode)) = self.plan_source.clone() else {
            return Ok(());
        };
        let config =
            config::FileConfig::open(&path).map_err(|e| format!("replan: re-read failed: {e}"))?;
        let sections = playback::resolve_loops(&config).map_err(|e| format!("replan: {e}"))?;
        match mode {
            SessionMode::Playback => {
                let prev_episode = self
                    .playback_live
                    .as_ref()
                    .map(|p| p.data.lock().unwrap().episodes.clone())
                    .unwrap_or_default();
                let rebuilt = self.rebuild_playback_lines(&config, &path)?;
                let swapped = self.resolve_swapped_sink(&config, rebuilt.output_port.as_deref())?;
                // The sections and the lines swap under both locks at once
                // (`loop_sections` first, the render worker's order), and the
                // fresh sink under the same lock pair: the worker renders and
                // plays a window holding playback then sink, so no window
                // interleaves new lines with the old sink or old lines with
                // the new one — an in-flight window drains to the current sink.
                let mut sections_guard = self.loop_sections.lock().unwrap();
                let mut playback_guard = self.playback.lock().unwrap();
                if let Some(new_sink) = swapped {
                    *self.sink.lock().unwrap() = new_sink;
                    self.wired_output_port = rebuilt.output_port;
                }
                *sections_guard = sections;
                *playback_guard = rebuilt.lines;
                // An armed pass keeps its gathered episode audible across a
                // re-plan: the fresh mixes re-merge the document curves with
                // every point captured so far (a failed re-merge leaves the
                // new doc-only mixes playing).
                self.rebind_playback_episode(prev_episode)?;
            }
            SessionMode::Take => {
                // The shared bed builder keeps a notes-only take's shape on a
                // replan: the click + every non-target clip line + the live
                // pushed-notes line (its shared episode keeps the captured
                // notes) from the updated document.
                let bed = self
                    .build_take_bed(&config, &path, &sections, self.recording_offset)
                    .map_err(|e| format!("replan: {e}"))?;
                let swapped = self.resolve_swapped_sink(&config, bed.output_port.as_deref())?;
                // The take's click+clip bed replaces the timeline atomically
                // (the shared metronome line handle is untouched so live
                // tempo/meter rebase keeps working); a changed clip route
                // swaps the sink under the same lock pair the worker uses.
                let mut playback_guard = self.playback.lock().unwrap();
                if let Some(new_sink) = swapped {
                    *self.sink.lock().unwrap() = new_sink;
                    self.wired_output_port = bed.output_port.clone();
                }
                *playback_guard = bed.lines;
            }
        }
        Ok(())
    }

    /// Rebuilds a playback session's timeline from the document: raw
    /// per-clip recipes wrapped in swappable live mixes (the take's monitor
    /// design), so the rebuilt plan still applies `send autom` live and an
    /// armed pass stays capture-capable after a re-plan. Shares the live-mix
    /// binding with a fresh [`crate::plan::wrap_playback_live`] so the two
    /// can never drift. Replaces `playback_live`'s recipes and mix handles
    /// from the fresh document (episodes reset; call
    /// `rebind_playback_episode` to re-apply a gathered episode). Returns
    /// the lines and the output port they route to.
    fn rebuild_playback_lines(
        &mut self,
        config: &config::FileConfig,
        path: &Path,
    ) -> Result<RebuiltPlayback, String> {
        let base = path.parent().unwrap_or(std::path::Path::new("."));
        let sections = playback::resolve_loops(config).map_err(|e| format!("replan: {e}"))?;
        let built = playback::build_playback_recipes(config, base, Some(&sections))
            .map_err(|e| e.to_string())?;
        // Midi tracks join the rebuilt plan the same way as a fresh one, so a
        // tempo change relocates note clips with the grid and a document
        // midi edit is adopted at the next quantum boundary.
        let built = crate::CarmaEngine::merge_midi_recipes(
            config,
            path,
            &sections,
            self.midi_link.clone(),
            built,
            None,
            false,
        )
        .map_err(|e| format!("replan: {e}"))?;
        let output_port = built.output_port.clone();
        let (lines, live) =
            crate::plan::wrap_playback_live(config, path, built).map_err(|e| e.to_string())?;
        self.playback_live = Some(live);
        Ok(RebuiltPlayback { lines, output_port })
    }

    /// Re-merges a playback session's current episode into its rebuilt mix
    /// handles, so an armed pass stays audible across a live re-plan. The grid
    /// is built on demand; a project without a usable tempo map refuses the
    /// re-merge, leaving the fresh doc-only mixes playing.
    fn rebind_playback_episode(
        &self,
        prev: std::collections::HashMap<crate::live::AutomTarget, Vec<(f64, f64)>>,
    ) -> Result<(), String> {
        if prev.is_empty() {
            return Ok(());
        }
        let Some(live) = &self.playback_live else {
            return Ok(());
        };
        let Some(config_path) = self.plan_source.as_ref().map(|(p, _)| p.as_path()) else {
            return Ok(());
        };
        let grid = live.grid_for_binding(config_path)?;
        let mut data = live.data.lock().unwrap();
        data.episodes = prev;
        let targets: Vec<crate::live::AutomTarget> = data.episodes.keys().cloned().collect();
        for target in targets {
            data.apply_point(&target, &grid)?;
        }
        Ok(())
    }

    /// Builds a fresh output sink for a rebuilt clip route when it differs
    /// from the port the running session's sink is wired to, so the live
    /// re-plan can swap devices at a quantum boundary. An unresolved route
    /// (a port id missing from `ports.outputs`, or a name no device matches)
    /// errors, leaving the old sink and plan playing, never a silent wrong
    /// device. The same `fake` flag the route resolved against at plan time
    /// picks the replacement: a `FakeOutputSink` for a fake session, a real
    /// `PipeWireOutputSink` otherwise.
    fn resolve_swapped_sink(
        &self,
        config: &config::FileConfig,
        port_id: Option<&str>,
    ) -> Result<Option<Box<dyn interfaces::OutputSink + Send>>, String> {
        let Some(port_id) = port_id else {
            return Ok(None); // clipless rebuilt doc: keep the running sink
        };
        if self.wired_output_port.as_deref() == Some(port_id) {
            return Ok(None); // same route: no swap
        }
        let dev = Self::resolve_clip_output_route(config, port_id, self.fake)
            .map_err(|e| e.to_string())?;
        let sink: Box<dyn interfaces::OutputSink + Send> = if self.fake {
            match &self.fake_surface {
                Some(surface) => {
                    let start = self.clock.lock().unwrap().now();
                    Box::new(surface.output_sink_for_at(&dev, start))
                }
                None => Box::new(audio_io::FakeOutputSink::new()),
            }
        } else {
            Box::new(audio_io::PipeWireOutputSink::new(&dev).map_err(|e| format!("pipewire: {e}"))?)
        };
        Ok(Some(sink))
    }

    /// Renders one metronome beat from a project file and plays its click
    /// through the output sink. Returns the sink's total frames played, so a
    /// caller (or test) can confirm the beat audio reached the playback path:
    /// config → metronome → sink, the shared audio route.
    pub fn render_beat(&mut self, file: &Path) -> Result<u64, EngineError> {
        let mut line = Self::click_line_from_file(file)?;
        let frames = line.click_frames() as usize;
        let mut out = vec![0.0f32; frames * CHANNELS];
        line.render(0, &mut out);
        self.sink.lock().unwrap().play(&out);
        Ok(self.sink.lock().unwrap().frames_played())
    }

    /// Records continuously until Ctrl-C or until the take ends on a write
    /// error (e.g. disk full), then finalizes and surfaces the outcome.
    /// Installs the process-wide Ctrl-C handler and blocks until either
    /// happens.
    pub fn record_until_signal(&mut self, out_path: &Path) -> Result<(), EngineError> {
        self.record_with_metronome(out_path, None, None)
    }

    /// Records a project take until Ctrl-C or a terminating write error,
    /// honoring the engine's count-off capture offset. When the metronome click
    /// line is present, its tempo/meter map drives a live per-beat callback
    /// invoked once per beat: `.` for other beats, `|` for the downbeat once
    /// recording has started, and `\` for the downbeat while still inside the
    /// count-off pre-roll, so it is visually obvious when the count-off ends
    /// and the take begins. The callback runs on the calling thread and
    /// receives `(downbeat, in_count_off)`. The callback is invoked during the
    /// count-off pre-roll.
    pub fn record_with_metronome(
        &mut self,
        out_path: &Path,
        line: Option<&ClickLine>,
        per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) -> Result<(), EngineError> {
        self.start(out_path)?;
        let (tx, rx) = mpsc::channel::<()>();
        let signaler = tx.clone();
        ctrlc::set_handler(move || {
            let _ = signaler.send(());
        })
        .map_err(|e| {
            // Recording already began; stop cleanly so the worker exits and the
            // WAV is finalized to a valid file before we report the error.
            let _ = self.stop();
            EngineError::Start(format!("cannot install signal handler: {e}"))
        })?;
        // Keep the sender alive so `rx` does not close while recording.
        let _alive = tx;
        // Wait for Ctrl-C, but also end promptly when the record worker stops
        // on a write error: the take is over and the caller must learn it
        // failed instead of hanging until another signal.
        self.wait_for_stop_with_beats(&rx, line, per_beat);
        self.stop()
    }

    /// Plays the metronome click through the engine's output sink with no
    /// recording, paced to wall clock so the click stays sample-accurate,
    /// until Ctrl-C (an indefinite run) or after `bars` whole bars. When
    /// `per_beat` is given it is invoked once per rendered beat as
    /// `(downbeat, false)` (the count-off flag is unused here: a standalone
    /// metronome has no recording phase). A bars-limited run exits on its own
    /// and installs no process-wide signal handler, keeping deterministic
    /// tests independent of the global SIGINT handler.
    pub fn run_metronome(
        &mut self,
        mut line: ClickLine,
        bars: Option<u64>,
        mut per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) -> Result<(), EngineError> {
        use std::time::{Duration, Instant};

        // A bars-limited run ends at the first frame at or beyond `bars` whole
        // bars under the tempo/meter maps (a changing bar length is summed),
        // rather than assuming a single fixed beat period.
        let total = match bars {
            Some(b) if b > 0 => line.end_frame_of_bars(b),
            _ => u64::MAX,
        };
        let rx = if bars.is_none() {
            let (tx, rx) = mpsc::channel::<()>();
            let signaler = tx.clone();
            ctrlc::set_handler(move || {
                let _ = signaler.send(());
            })
            .map_err(|e| EngineError::Start(format!("cannot install signal handler: {e}")))?;
            // Keep the sender alive so `rx` stays open while playing.
            let _alive = tx;
            Some(rx)
        } else {
            None
        };

        let started = Instant::now();
        let mut position = 0u64;
        let mut rendered = 0u64;
        let mut last_beat = -1i64;
        loop {
            if let Some(rx) = &rx {
                if rx.try_recv().is_ok() {
                    break;
                }
            }
            if position >= total {
                break;
            }
            let target = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
            if target <= rendered {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            // Clamp to the run's total so a `--bars`-limited run ends exactly on
            // the last bar boundary instead of rendering up to one quantum past
            // it (for an indefinite run `total` is `u64::MAX`, so this is a no-op).
            let n = (target - rendered)
                .min(QUANTUM as u64)
                .min(total.saturating_sub(position));
            let mut buf = vec![0.0f32; n as usize * CHANNELS];
            line.render(position, &mut buf);
            self.sink.lock().unwrap().play(&buf);
            position = position.wrapping_add(n);
            rendered = rendered.wrapping_add(n);
            if let Some(cb) = per_beat.as_mut() {
                // Count a beat only once its start frame lies strictly inside what
                // was rendered, so a bars-limited run's boundary beat (whose click
                // is not played) is not labelled as if it had sounded. The grid
                // and downbeat follow the tempo/meter maps.
                let now_k = line.beat_at_frame(position.saturating_sub(1)) as i64;
                while last_beat < now_k {
                    last_beat += 1;
                    cb(line.is_downbeat(last_beat as u64), false);
                }
            }
        }
        Ok(())
    }

    /// Runs a playback session over `lines`, paced by wall clock like
    /// [`CarmaEngine::run_metronome`]: a worker renders the lines into the
    /// engine's output sink in quantum windows and advances the session clock
    /// so `status` and the daemon's position events grow. The worker stops on
    /// its own when [`CarmaEngine::stop_playback`] flips the flag — no signal
    /// is involved. Zero lines is a legal (silent) session: the clock still
    /// advances, the sink gets nothing. The lines replace the engine's
    /// playback timeline for the session's duration.
    ///
    /// When loop sections are set, each window is split into sub-windows at
    /// the section boundaries (entry, seam, count end) and every sub-window
    /// renders at its folded position (`folded_position`), so a window
    /// crossing a section's end frames the tail then the head of the section
    /// contiguously inside the one sink block the window renders. A pause
    /// renders a 0.05 s fade-out first (the session clock continues through
    /// it) and only then freezes, so the sound soft-stops instead of
    /// clicking; a resume during the fade cancels it and keeps playing.
    pub fn run_playback(
        &mut self,
        lines: Vec<Box<dyn PlaybackSource + Send>>,
    ) -> Result<(), EngineError> {
        // One session per engine: a playback run and a take are exclusive
        // here (the daemon enforces the same on its single slot).
        if self.recording.load(Ordering::Acquire) || self.playing.load(Ordering::Acquire) {
            return Err(EngineError::Start("already playing".into()));
        }
        *self.playback.lock().unwrap() = lines;
        {
            let mut clk = self.clock.lock().unwrap();
            clk.reset();
            clk.advance(self.playback_start);
        }
        // A new session starts unpaused: `paused` is only meaningful while a
        // worker is alive, and `stop_playback` does not clear it, so a stop
        // from a paused session would otherwise leave the next run frozen.
        self.paused.store(false, Ordering::Release);
        self.playing.store(true, Ordering::Release);
        // A fresh session renders from `playback_start` and has advanced no
        // frames; a later `jump_playback` rebases and re-counts from here.
        self.playback_base
            .store(self.playback_start, Ordering::Release);
        self.playback_rendered.store(0, Ordering::Release);

        let playback = Arc::clone(&self.playback);
        let sink = Arc::clone(&self.sink);
        let clock = Arc::clone(&self.clock);
        let playing = Arc::clone(&self.playing);
        let paused = Arc::clone(&self.paused);
        let sections = Arc::clone(&self.loop_sections);
        let base = Arc::clone(&self.playback_base);
        let rendered_box = Arc::clone(&self.playback_rendered);
        let handle = std::thread::spawn(move || {
            use std::time::{Duration, Instant};
            let started = Instant::now();
            let mut rendered = 0u64;
            // Wall-clock paused time accumulated while the session is paused,
            // subtracted from `started.elapsed()` so the render target does
            // not jump ahead past the pause: on resume the clock continues
            // from the frozen position instead of catching up.
            let mut pause_elapsed = Duration::ZERO;
            let mut pause_anchor: Option<Instant> = None;
            let mut buf = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut scratch = vec![0.0f32; QUANTUM as usize * CHANNELS];
            // The pause fade-out: when `paused` first sets, the worker keeps
            // rendering (and advancing the clock) for [`PAUSE_FADE_FRAMES`]
            // more frames with a gain ramp down to zero, so the sound fades
            // out instead of clicking (DAW behavior); only then does the
            // session truly freeze. `fade_left` counts the remaining ramp
            // frames; `fading` is what tells "fade in progress" from "fade
            // finished, frozen".
            let mut fading = false;
            let mut fade_left: u64 = 0;
            loop {
                if !playing.load(Ordering::Acquire) {
                    break;
                }
                if paused.load(Ordering::Acquire) {
                    if !fading {
                        // Begin the fade-out: render and play up to the fade
                        // length more, then freeze.
                        fading = true;
                        fade_left = PAUSE_FADE_FRAMES;
                    } else if fade_left == 0 {
                        // Fade done: truly frozen — accumulate wall time and
                        // wait; do not render or advance the clock.
                        if pause_anchor.is_none() {
                            pause_anchor = Some(Instant::now());
                        }
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                } else if fading {
                    // Resume landed mid-fade: cancel the fade and carry on
                    // from wherever the clock got to.
                    fading = false;
                    fade_left = 0;
                }
                if let Some(anchor) = pause_anchor.take() {
                    pause_elapsed = pause_elapsed.saturating_add(anchor.elapsed());
                }
                let active = started.elapsed() - pause_elapsed;
                let target = (active.as_secs_f64() * SAMPLE_RATE as f64) as u64;
                if target <= rendered {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let mut n = (target - rendered).min(QUANTUM as u64) as usize;
                if fading {
                    n = n.min(fade_left as usize);
                }
                // The render origin is read fresh every window, so a live
                // `jump_playback` rebase lands the next window on the moved
                // frame while the session keeps advancing from there.
                let pos = base.load(Ordering::Relaxed).wrapping_add(rendered);
                let resolved = sections.lock().unwrap().clone();
                let mut lines = playback.lock().unwrap();
                // Hold playback then sink — the same order `replan_session`
                // acquires them — so a live sink swap serializes against
                // in-flight windows: an already-rendered window drains to the
                // current sink and the replacement takes over only at the next
                // boundary, never mid-window.
                if !lines.is_empty() {
                    let (mix, scratch) = (&mut buf[..n * CHANNELS], &mut scratch[..n * CHANNELS]);
                    render_lines_window(&mut lines, &resolved, pos, mix, scratch);
                    if fading {
                        // The ramp runs over the whole fade window: the first
                        // kept frame plays at full level, the last at silence,
                        // so nothing clips at either end.
                        let total = PAUSE_FADE_FRAMES as f64;
                        let done = total - fade_left as f64;
                        for (j, sample) in mix.iter_mut().enumerate() {
                            let gain = 1.0 - (done + (j / CHANNELS) as f64) / total;
                            *sample *= gain.max(0.0) as f32;
                        }
                    }
                    sink.lock().unwrap().play(mix);
                }
                drop(lines);
                clock.lock().unwrap().advance(n as u64);
                rendered = rendered.wrapping_add(n as u64);
                rendered_box.store(rendered, Ordering::Relaxed);
                if fading {
                    fade_left = fade_left.saturating_sub(n as u64);
                }
            }
        });
        self.handle = Some(handle);
        Ok(())
    }

    /// Jumps a running playback session to an absolute timeline frame `frame`
    /// by rebasing the worker's render origin: the next rendered window starts
    /// at `frame` and the session clock continues from there, so a `move`
    /// while playing moves the playhead while playback keeps advancing at the
    /// wall-clock rate. On a looped session the target is the absolute
    /// timeline; the worker's normal loop folding applies from the new
    /// position. Errors when no playback session is running (a recording take
    /// or an idle engine); a paused session stays paused after the jump.
    pub fn jump_playback(&self, frame: u64) -> Result<(), EngineError> {
        if !self.playing.load(Ordering::Acquire) {
            return Err(EngineError::Start("not playing".into()));
        }
        let rendered = self.playback_rendered.load(Ordering::Relaxed);
        // Rebase so the next rendered window (at `playback_base + rendered`)
        // lands exactly on `frame`; the session then grows from there. The
        // session clock is reset to `frame` to match the new render origin.
        self.playback_base
            .store(frame.wrapping_sub(rendered), Ordering::Release);
        let mut clk = self.clock.lock().unwrap();
        clk.reset();
        clk.advance(frame);
        // A move into a stateful pass must restart it: the transport twin
        // re-selects its session so the host reloads the instrument fresh
        // from the moved frame (the tone double is unaffected — it has no
        // memory to reset). Rendered in the same window the worker renders
        // the moved position.
        if let Some(link) = &self.midi_link {
            link.restart_sessions();
        }
        Ok(())
    }

    /// Stops a playback session started by [`CarmaEngine::run_playback`]:
    /// flips the worker's flag and joins it so the rendered position (the
    /// session clock) settles at its final value. A no-op when nothing is
    /// playing.
    pub fn stop_playback(&mut self) {
        if !self.playing.load(Ordering::Acquire) {
            return;
        }
        self.playing.store(false, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    /// Freezes a running playback session: the worker stops rendering and
    /// advancing the clock but stays alive, so a later resume continues from
    /// the frozen position. A no-op when no playback session is running.
    pub fn pause_playback(&self) {
        if !self.playing.load(Ordering::Acquire) {
            return;
        }
        self.paused.store(true, Ordering::Release);
    }

    /// Unfreezes a paused playback session, continuing from the frozen
    /// position. A no-op when the session was not paused.
    pub fn resume_playback(&self) {
        self.paused.store(false, Ordering::Release);
    }

    /// Whether the running playback session is paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Blocks until the take ends: Ctrl-C (a message on `rx`), a write error
    /// in the record worker, or an external stop. When `beat_period > 0`, also
    /// invokes `per_beat` once per beat as `(downbeat, in_count_off)`. Count-off
    /// beats are timed by real elapsed time over the pre-roll window so the
    /// indicator keeps pace with the clicks being played; recording beats are
    /// emitted only once backed by captured frames so the indicator never runs
    /// ahead of the take.
    pub(crate) fn wait_for_stop_with_beats(
        &self,
        rx: &mpsc::Receiver<()>,
        line: Option<&ClickLine>,
        mut per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) {
        let started = std::time::Instant::now();
        // Count-off pacing uses the tempo in effect at beat 0 (the first
        // segment); the grid and downbeat cadence come from the click line's
        // maps, so the indicator follows tempo/meter changes.
        let count_off_beats = line.map_or(0, |l| l.count_off_beats()) as i64;
        let beat_period = line.map_or(0, |l| l.period().max(1.0) as u64);
        let mut count_off_printed: i64 = -1;
        let mut take_printed: i64 = -1;
        let mut saw_capture = false;
        loop {
            if rx
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_ok()
            {
                return;
            }
            let w = self.frames.load(Ordering::Relaxed);
            // Before the first recorded frame the count-off pre-roll is still
            // running; after it the take beats are shown.
            if w > 0 {
                saw_capture = true;
            }
            if beat_period > 0 {
                if let (Some(l), Some(cb)) = (line, per_beat.as_mut()) {
                    if saw_capture {
                        // Recording: print beats backed by captured frames, so
                        // the indicator never runs ahead of the take.
                        let k = l.beat_at_frame(w) as i64;
                        while take_printed < k {
                            take_printed += 1;
                            cb(l.is_downbeat(take_printed as u64), false);
                        }
                    } else if count_off_beats > 0 {
                        // Count-off: tick beats by real elapsed time so the
                        // indicator keeps pace with the clicks being played.
                        let beats_due = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64
                            / beat_period as f64) as i64;
                        let end = beats_due.min(count_off_beats - 1);
                        while count_off_printed < end {
                            count_off_printed += 1;
                            cb(l.is_downbeat(count_off_printed as u64), true);
                        }
                    }
                }
            }
            if self.write_error.lock().unwrap().is_some() || !self.recording.load(Ordering::Acquire)
            {
                return;
            }
        }
    }
}
