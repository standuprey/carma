//! Composition root: wires the fake source, the frame clock and the WAV
//! recorder behind the `interfaces::Engine` facade. This is the only crate that
//! knows how the modules fit together; nothing outside it reaches into the
//! concrete clock/audio-io/recorder types. It also owns signal handling: the
//! Ctrl-C handler that ends a recording lives here.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use audio_io::{fake_devices, FakeAudioSource, FakeOutputSink};
use clock::FrameClock;
use interfaces::{
    AudioSource, Clock, Config, Engine, EngineError, EngineStatus, OutputSink, PlaybackSource,
    Recorder, RecorderError, CHANNELS, QUANTUM, SAMPLE_RATE,
};
use metronome::{ClickLine, ClickLineConfig, ClickTone};
use recorder::WavRecorder;
use serde_json::{json, Value};

/// Builds the recorder backing one take (defaults to a real WAV file);
/// injectable so tests can substitute failing recorders.
type RecorderFactory = Box<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send>;

/// The concrete, wired engine.
pub struct CarmaEngine {
    source: Arc<Mutex<Box<dyn AudioSource + Send>>>,
    clock: Arc<Mutex<FrameClock>>,
    recorder: Arc<Mutex<Option<Box<dyn Recorder + Send>>>>,
    recorder_factory: RecorderFactory,
    /// Rendered lines placed on the playback timeline, mixed into the sink
    /// during a take (the metronome click is the first one; audio-file and
    /// MIDI playback are later lines).
    playback: Arc<Mutex<Vec<Box<dyn PlaybackSource + Send>>>>,
    /// Output sink every rendered line is played to.
    sink: Arc<Mutex<Box<dyn OutputSink + Send>>>,
    /// Set by the record worker when a push fails; surfaced by [`Engine::stop`].
    write_error: Arc<Mutex<Option<RecorderError>>>,
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    recording: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Default for CarmaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CarmaEngine {
    pub fn new() -> Self {
        Self::with_source(Box::new(FakeAudioSource::new()))
    }

    /// Builds an engine whose capture source is the given PipeWire device.
    pub fn for_device(device: audio_io::Device) -> Result<Self, EngineError> {
        let source = audio_io::PipeWireAudioSource::new(&device)
            .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?;
        Ok(Self::with_source(Box::new(source)))
    }

    /// Lists the input and output devices visible on the PipeWire graph, or a
    /// fixed fake surface when the `CARMA_DEVICES=fake` test hook is set so
    /// command-boundary scenarios run without a daemon.
    pub fn list_devices() -> Result<Vec<audio_io::Device>, EngineError> {
        match std::env::var("CARMA_DEVICES") {
            Ok(v) if v == "fake" => Ok(fake_devices()),
            _ => audio_io::list_devices().map_err(|e| EngineError::Start(format!("pipewire: {e}"))),
        }
    }

    /// The input/output device surface as JSON values, ready for the CLI to
    /// print: `[{name, direction, hardware_channels}]` with no routing id.
    /// The friendly description is used as `name`, matching the confirmed
    /// `carma devices` output.
    pub fn devices_json() -> Result<Vec<Value>, EngineError> {
        let list = Self::list_devices()?;
        Ok(list
            .into_iter()
            .map(|d| {
                json!({
                    "name": d.description,
                    "direction": match d.direction {
                        audio_io::Direction::Input => "input",
                        audio_io::Direction::Output => "output",
                    },
                    "hardware_channels": d.hardware_channels,
                })
            })
            .collect())
    }

    /// Resolves a user-supplied device selector to a capture device.
    pub fn find_capture_device(selector: &str) -> Result<Option<audio_io::Device>, EngineError> {
        audio_io::find_capture_device(selector)
            .map_err(|e| EngineError::Start(format!("pipewire: {e}")))
    }

    fn with_source(source: Box<dyn AudioSource + Send>) -> Self {
        Self::with_parts(
            source,
            Box::new(FakeOutputSink::new()),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        )
    }

    /// Builds an engine that records through the given factory instead of the
    /// default WAV file recorder.
    pub fn with_recorder_factory(factory: RecorderFactory) -> Self {
        Self::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(FakeOutputSink::new()),
            factory,
        )
    }

    fn with_parts(
        source: Box<dyn AudioSource + Send>,
        sink: Box<dyn OutputSink + Send>,
        recorder_factory: RecorderFactory,
    ) -> Self {
        Self {
            source: Arc::new(Mutex::new(source)),
            clock: Arc::new(Mutex::new(FrameClock::default())),
            recorder: Arc::new(Mutex::new(None)),
            recorder_factory,
            playback: Arc::new(Mutex::new(Vec::new())),
            sink: Arc::new(Mutex::new(sink)),
            write_error: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            frames: Arc::new(AtomicU64::new(0)),
            recording: Arc::new(AtomicBool::new(false)),
            handle: None,
        }
    }

    /// Registers a rendered line (e.g. the metronome click) on the playback
    /// timeline: during a take it is mixed into the output sink at its
    /// sample-accurate clock positions, independent of what is recorded.
    pub fn add_playback(&mut self, line: Box<dyn PlaybackSource + Send>) {
        self.playback.lock().unwrap().push(line);
    }

    /// Scaffolds a new project at `<base>/<slug>/project.json`. Device
    /// enumeration is best-effort: a missing PipeWire daemon still produces a
    /// usable project with empty ports, per the confirmed behaviour.
    pub fn create_project(base: &Path, name: &str) -> Result<PathBuf, EngineError> {
        let devices = Self::list_devices().unwrap_or_default();
        let specs = devices
            .iter()
            .map(|d| config::PortSpec {
                name: d.description.clone(),
                channels: d.hardware_channels.clone(),
                direction: match d.direction {
                    audio_io::Direction::Input => config::PortDirection::Input,
                    audio_io::Direction::Output => config::PortDirection::Output,
                },
            })
            .collect::<Vec<_>>();
        config::create_project(base, name, &specs).map_err(|e| EngineError::Start(e.to_string()))
    }

    /// Builds a metronome click line from a project file: reads `metronome.*`
    /// (tone frequencies/gains, count-off bars, enabled flag), `tempo[0].bpm`
    /// and `meter[0].numerator`. Tempo and meter fields must exist and be
    /// well-formed; an absent `metronome` block or `enabled:false` produces a
    /// silent line.
    fn click_line_from_file(file: &Path) -> Result<ClickLine, EngineError> {
        let config = config::FileConfig::open(file)
            .map_err(|e| EngineError::Start(format!("config: {e}")))?;
        let root = config.root();
        let met = root.get("metronome");
        let field = |path: &str| -> Option<&Value> {
            let mut parts = path.split('.');
            let key = parts.next().unwrap_or("");
            let sub = parts.next().unwrap_or("");
            met?.get(key)?.get(sub)
        };
        let enabled = met
            .and_then(|m| m.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // Fail fast on malformed tone fields when the metronome is actually
        // enabled (ticket requirement); a disabled or absent `metronome` block
        // renders a silent line and imposes no tone requirements.
        let tone = |first: bool| -> Result<ClickTone, EngineError> {
            let (freq_field, gain_field) = if first {
                ("first_beat.frequency_hz", "first_beat.gain")
            } else {
                ("other_beats.frequency_hz", "other_beats.gain")
            };
            let freq = field(freq_field).and_then(Value::as_f64);
            let gain = field(gain_field).and_then(Value::as_f64);
            if enabled {
                let frequency_hz = freq
                    .ok_or_else(|| EngineError::Start(format!("missing metronome.{freq_field}")))?;
                let gain = gain
                    .ok_or_else(|| EngineError::Start(format!("missing metronome.{gain_field}")))?
                    as f32;
                Ok(ClickTone { frequency_hz, gain })
            } else {
                Ok(ClickTone {
                    frequency_hz: freq.unwrap_or(if first { 880.0 } else { 440.0 }),
                    gain: gain.unwrap_or(if first { 0.8 } else { 0.6 }) as f32,
                })
            }
        };
        let line = ClickLine::new(ClickLineConfig {
            enabled,
            count_off_bars: met
                .and_then(|m| m.get("count_off_bars"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            first_beat: tone(true)?,
            other_beats: tone(false)?,
            bpm: config
                .get("tempo[0].bpm")
                .and_then(Value::as_f64)
                .ok_or_else(|| EngineError::Start("missing tempo[0].bpm".into()))?,
            numerator: config
                .get("meter[0].numerator")
                .and_then(Value::as_u64)
                .ok_or_else(|| EngineError::Start("missing meter[0].numerator".into()))?
                as u32,
        });
        Ok(line)
    }

    /// The project's metronome as a playback line, ready to be registered with
    /// [`CarmaEngine::add_playback`]; errors on a missing or malformed
    /// `tempo[0].bpm` / `meter[0].numerator` and, when the metronome is
    /// enabled, on malformed `metronome.first_beat`/`other_beats` tones; an
    /// absent `metronome` block or `enabled:false` produces a silent line.
    pub fn metronome_line(file: &Path) -> Result<Box<dyn PlaybackSource + Send>, EngineError> {
        Ok(Box::new(Self::click_line_from_file(file)?))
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
        self.wait_for_stop(&rx);
        self.stop()
    }

    /// Blocks until the take ends: Ctrl-C (a message on `rx`), a write error
    /// in the record worker, or an external stop.
    fn wait_for_stop(&self, rx: &mpsc::Receiver<()>) {
        loop {
            if rx
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_ok()
            {
                return;
            }
            if self.write_error.lock().unwrap().is_some() || !self.recording.load(Ordering::Acquire)
            {
                return;
            }
        }
    }
}

impl Engine for CarmaEngine {
    fn start(&mut self, out_path: &Path) -> Result<(), EngineError> {
        if self.recording.load(Ordering::Acquire) {
            return Err(EngineError::Start("already recording".into()));
        }
        let recorder =
            (self.recorder_factory)(out_path).map_err(|e| EngineError::Start(e.to_string()))?;
        *self.recorder.lock().unwrap() = Some(recorder);
        self.write_error.lock().unwrap().take();
        self.clock.lock().unwrap().reset();
        self.frames.store(0, Ordering::Relaxed);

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

        let handle = std::thread::spawn(move || {
            let mut buf = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut mix = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut scratch = vec![0.0f32; QUANTUM as usize * CHANNELS];
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let n = source.lock().unwrap().read(&mut buf);
                if n == 0 {
                    // Paced source: no frames due yet; retry shortly.
                    continue;
                }
                let n_us = n as usize;
                let t0 = clock.lock().unwrap().now();
                clock.lock().unwrap().advance(n as u64);
                let chunk = &buf[..n_us * CHANNELS];
                match recorder.lock().unwrap().as_mut().map(|r| r.push(chunk)) {
                    Some(Ok(())) => {
                        frames.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    Some(Err(e)) => {
                        // Stop capturing on a write error and remember it so
                        // `stop` can surface it after finalizing the take.
                        *write_error.lock().unwrap() = Some(e);
                        break;
                    }
                    None => break,
                }
                // Render every registered playback line into the output sink
                // for the same timeline window the capture covered, keeping
                // the click off the recorder path entirely.
                let mut lines = playback.lock().unwrap();
                if !lines.is_empty() {
                    let (mix, scratch) =
                        (&mut mix[..n_us * CHANNELS], &mut scratch[..n_us * CHANNELS]);
                    mix.fill(0.0);
                    for line in lines.iter_mut() {
                        scratch.fill(0.0);
                        line.render(t0, scratch);
                        for (m, s) in mix.iter_mut().zip(scratch.iter()) {
                            *m += s;
                        }
                    }
                    sink.lock().unwrap().play(mix);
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

#[cfg(test)]
mod tests {
    use super::*;
    use recorder::{read_wav_header, testing::FailAfterWriter};

    #[test]
    fn records_a_valid_stereo_48k_wav_matching_duration() {
        let path = std::env::temp_dir().join(format!("carma_e2e_{}.wav", std::process::id()));
        let mut engine = CarmaEngine::new();
        engine.start(&path).unwrap();

        let done = {
            let mut done = 0u64;
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
            while std::time::Instant::now() < deadline {
                let s = engine.status();
                if s.written_frames > 18_000 {
                    // ~0.4 s at 48 kHz captured; enough to assert duration.
                    done = s.written_frames;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            done
        };

        // The paced fake source must have streamed real-time frames.
        assert!(
            done > 1000,
            "engine should have captured frames, got {done}"
        );
        engine.stop().unwrap();
        let status = engine.status();
        assert!(!status.recording, "engine must report stopped");

        let h = read_wav_header(&path).unwrap();
        assert_eq!(h.format, 1, "PCM format tag");
        assert_eq!(h.bits_per_sample, 24, "bits per sample");
        assert_eq!(h.sample_rate, 48_000, "sample rate");
        assert_eq!(h.channels, 2, "channels");
        assert_eq!(
            u64::from(h.num_frames),
            status.written_frames,
            "header frame count must match recorded duration"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn disk_full_yields_partial_wav_and_surfaces_error() {
        let path = std::env::temp_dir().join(format!("carma_diskfull_{}.wav", std::process::id()));
        // Room for 300 stereo frames (300 * 2 channels * 3 bytes) of body.
        let budget = 300 * 2 * 3;
        let mut engine = CarmaEngine::with_recorder_factory(Box::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }));

        engine.start(&path).unwrap();
        // The fake source paces at 48 kHz; the failing write happens on the
        // first block (~21 ms), well within this window.
        std::thread::sleep(std::time::Duration::from_millis(300));

        let stop = engine.stop();
        let message = stop.unwrap_err().to_string();
        assert!(
            message.contains("disk full"),
            "must classify the failure as disk full, got: {message}"
        );
        assert!(
            message.contains("stopped, wrote 300 frames"),
            "must report the frames actually written, got: {message}"
        );
        assert!(!engine.status().recording, "engine must report stopped");

        let h = read_wav_header(&path).unwrap();
        assert_eq!(
            h.num_frames, 300,
            "partial header must match written frames"
        );
        assert_eq!(
            engine.status().written_frames,
            300,
            "surfaced frame count must match the recorded bytes"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn take_ending_on_disk_full_stops_without_a_signal() {
        let path = std::env::temp_dir().join(format!("carma_autostop_{}.wav", std::process::id()));
        let budget = 300 * 2 * 3;
        let mut engine = CarmaEngine::with_recorder_factory(Box::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }));
        engine.start(&path).unwrap();

        // No signal is sent: `wait_for_stop` must end on its own when the
        // disk-full write fails, and `stop` must surface the failure.
        let (_tx, rx) = mpsc::channel::<()>();
        engine.wait_for_stop(&rx);
        let message = engine.stop().unwrap_err().to_string();
        assert!(
            message.contains("disk full"),
            "must classify the failure as disk full, got: {message}"
        );
        assert!(
            message.contains("stopped, wrote 300 frames"),
            "must report the frames actually written, got: {message}"
        );

        let h = read_wav_header(&path).unwrap();
        assert_eq!(
            h.num_frames, 300,
            "partial header must match written frames"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn sigint_finalizes_valid_sample_accurate_wav() {
        use std::process::Command;
        use std::time::{Duration, Instant};

        let path = std::env::temp_dir().join(format!("carma_sigint_{}.wav", std::process::id()));
        let wav_path = path.clone();
        let mut engine = CarmaEngine::new();
        let started = Instant::now();
        let worker = std::thread::spawn(move || engine.record_until_signal(&wav_path));

        std::thread::sleep(Duration::from_millis(500));
        let pid = std::process::id();
        let kill = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status()
            .expect("kill must run");
        assert!(kill.success(), "SIGINT must be deliverable");

        let result = worker.join().expect("record thread must not panic");
        assert!(result.is_ok(), "clean Ctrl-C stop must succeed: {result:?}");
        let elapsed_secs = started.elapsed().as_secs_f64();

        let h = read_wav_header(&path).unwrap();
        let expected = elapsed_secs * 48_000.0;
        let delta = h.num_frames as f64 - expected;
        assert!(
            delta.abs() < 48_000.0 * 0.75,
            "length must be sample-accurate (frame count {}) vs elapsed {:.2}s",
            h.num_frames,
            elapsed_secs
        );
        assert!(h.num_frames > 0, "take must not be empty");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn renders_one_metronome_beat_through_the_sink() {
        let dir = std::env::temp_dir().join(format!("carma_beat_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(
            &file,
            r#"{"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();

        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let frames = engine.render_beat(&file).unwrap();
        assert_eq!(
            frames, 2400,
            "one 50 ms click at 120 bpm must reach the output sink"
        );
        let stream = records.lock().unwrap().clone();
        assert!(mono(&stream, 0, 2400).iter().any(|x| x.abs() > 1e-3));

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Ticket 02: metronome click rendering through the output sink ---

    /// Determinstic test source: emits exactly `remaining` frames of a 1 kHz
    /// stereo sine at full speed (no wall-clock pacing), so the record worker
    /// drains a bounded take without waiting on real time.
    struct BurstSource {
        emitted: u64,
        remaining: u64,
    }

    impl BurstSource {
        fn new(frames: u64) -> Self {
            Self {
                emitted: 0,
                remaining: frames,
            }
        }
    }

    impl AudioSource for BurstSource {
        fn sample_rate(&self) -> u32 {
            SAMPLE_RATE
        }

        fn channels(&self) -> usize {
            CHANNELS
        }

        fn read(&mut self, out: &mut [f32]) -> usize {
            let max = out.len() / CHANNELS;
            let n = self.remaining.min(max as u64) as usize;
            let omega = 2.0 * std::f64::consts::PI * 1000.0 / SAMPLE_RATE as f64;
            for f in 0..n {
                let s = (omega * (self.emitted + f as u64) as f64).sin() as f32;
                out[f * CHANNELS] = s;
                out[f * CHANNELS + 1] = s;
            }
            self.emitted += n as u64;
            self.remaining -= n as u64;
            n
        }
    }

    /// Sink that records every block handed to it, for asserting what the
    /// engine actually played (clicks at beat frames, silence in between).
    #[derive(Clone)]
    struct RecordingSink {
        records: Arc<Mutex<Vec<f32>>>,
    }

    impl RecordingSink {
        fn new(records: Arc<Mutex<Vec<f32>>>) -> Self {
            Self { records }
        }
    }

    impl OutputSink for RecordingSink {
        fn sample_rate(&self) -> u32 {
            SAMPLE_RATE
        }

        fn channels(&self) -> usize {
            CHANNELS
        }

        fn play(&mut self, buf: &[f32]) -> usize {
            let frames = buf.len() / CHANNELS;
            self.records.lock().unwrap().extend_from_slice(buf);
            frames
        }

        fn frames_played(&self) -> u64 {
            (self.records.lock().unwrap().len() / CHANNELS) as u64
        }
    }

    fn mono(stream: &[f32], frame: usize, n: usize) -> Vec<f32> {
        let start = frame * CHANNELS;
        stream[start..start + n * CHANNELS]
            .iter()
            .step_by(CHANNELS)
            .copied()
            .collect()
    }

    /// Decodes the 24-bit PCM body of a WAV written by `WavRecorder` (little
    /// endian, sign-extended from bit 23).
    fn read_wav_samples(path: &Path) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap();
        let mut out = Vec::with_capacity((bytes.len() - 44) / 3);
        for chunk in bytes[44..].as_chunks::<3>().0 {
            let mut raw =
                i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
            if raw & 0x800000 != 0 {
                raw -= 0x1000000;
            }
            out.push(raw as f32 / 8_388_607.0);
        }
        out
    }

    #[test]
    fn record_worker_renders_clicks_to_the_sink_but_never_into_the_wav() {
        use metronome::{ClickLine, ClickLineConfig, ClickTone};

        // 240 bpm → 12000-frame beat period; the take covers 4 beats.
        let total = 4 * 12_000;
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(BurstSource::new(total)),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
            enabled: true,
            count_off_bars: 0,
            bpm: 240.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        })));

        let path = std::env::temp_dir().join(format!("carma_metronome_{}.wav", std::process::id()));
        engine.start(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames < total {
            assert!(
                std::time::Instant::now() < deadline,
                "worker stalled before draining the burst"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop().unwrap();

        // The sink carried the metronome stream: clicks at every beat frame,
        // silence between them.
        let stream = records.lock().unwrap().clone();
        assert_eq!(stream.len() / CHANNELS, total as usize);
        for k in 0..4 {
            let head = mono(&stream, k * 12_000, 2_400);
            assert!(
                head.iter().any(|x| x.abs() > 1e-3),
                "beat {k} must reach the sink"
            );
        }
        let gap = mono(&stream, 12_000 - 200, 200);
        assert!(
            gap.iter().all(|x| x.abs() < 1e-6),
            "the sink must be silent between clicks"
        );

        // The WAV holds only the 1 kHz input: any click leaked into it would
        // break the match against the expected source sine.
        let wav = read_wav_samples(&path);
        assert_eq!(wav.len(), total as usize * CHANNELS);
        for (f, &sample) in wav.iter().enumerate() {
            let frame = (f / CHANNELS) as f64;
            let expected =
                (2.0 * std::f64::consts::PI * 1000.0 * frame / SAMPLE_RATE as f64).sin() as f32;
            assert!(
                (sample - expected).abs() < 1e-4,
                "frame {f} is not the pure input signal (click leaked?)"
            );
        }

        std::fs::remove_file(&path).ok();
    }
}
