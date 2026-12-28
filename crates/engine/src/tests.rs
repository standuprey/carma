use super::*;

/// Shared fake-device binding catalog for plan-time tests; sets the data root
/// once so every plan resolves aliases against the fake device surface.
fn ensure_catalog() {
    use std::sync::OnceLock;
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("carma_test_data_{}_{}", std::process::id(), LABEL));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("devices/ports.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, CATALOG_JSON).unwrap();
        std::env::set_var("CARMA_DATA_DIR", &dir);
    });
}
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "engine";
use std::sync::mpsc;

use audio_io::FakeAudioSource;
use interfaces::SAMPLE_RATE;
use metronome::{ClickLine, ClickLineConfig, ClickTone};
use recorder::{read_wav_header, testing::FailAfterWriter, WavRecorder};

#[test]
fn records_a_valid_stereo_48k_wav_matching_duration() {
    ensure_catalog();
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
fn session_frames_counts_the_count_off_pre_roll() {
    ensure_catalog();
    let path = std::env::temp_dir().join(format!("carma_session_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    // A 0.5 s count-off pre-roll (half of the real-time 1 s pacing below).
    engine.recording_offset = 24_000;
    engine.start(&path).unwrap();

    // Well inside the pre-roll: nothing captured yet, but the session
    // clock has already advanced through pre-roll frames.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        engine.status().written_frames,
        0,
        "pre-roll must not capture"
    );
    let pre_roll = engine.session_frames();
    assert!(
        pre_roll >= 10_000,
        "session clock must count pre-roll frames, got {pre_roll}"
    );

    // Past the pre-roll, capture starts and the clock keeps counting.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "capture must start after the pre-roll"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        engine.session_frames() > pre_roll,
        "session clock must continue through the take"
    );

    engine.stop().unwrap();
    std::fs::remove_file(&path).ok();
}

#[test]
fn capture_started_flips_when_the_take_reaches_its_offset() {
    ensure_catalog();
    let path = std::env::temp_dir().join(format!("carma_capflag_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    // A 0.5 s count-off pre-roll (half of the real-time 1 s pacing below).
    engine.recording_offset = 24_000;
    engine.start(&path).unwrap();

    // Well inside the pre-roll: nothing captured yet and the flag still
    // says count-off, while the session clock has already advanced.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        engine.status().written_frames,
        0,
        "pre-roll must not capture"
    );
    assert!(
        !engine.capture_started(),
        "capture must not be flagged during the pre-roll"
    );
    let pre_roll = engine.session_frames();
    assert!(
        pre_roll < 24_000,
        "still inside the pre-roll, got {pre_roll}"
    );

    // Past the pre-roll the flag flips together with capture.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !engine.capture_started() {
        assert!(
            std::time::Instant::now() < deadline,
            "capture flag never flipped"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        engine.status().written_frames > 0,
        "capture must have written frames once flagged"
    );

    // A clean stop clears the flag.
    engine.stop().unwrap();
    assert!(
        !engine.capture_started(),
        "a stopped engine must not report capture"
    );

    std::fs::remove_file(&path).ok();
}

#[test]
fn a_take_without_count_off_starts_with_capture_flagged() {
    ensure_catalog();
    let path = std::env::temp_dir().join(format!("carma_capzero_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    engine.start(&path).unwrap();
    assert!(
        engine.capture_started(),
        "a take without count-off records from its first block"
    );
    engine.stop().unwrap();
    std::fs::remove_file(&path).ok();
}

#[test]
fn abort_take_during_pre_roll_leaves_no_wav_and_clears_the_engine() {
    ensure_catalog();
    let path = std::env::temp_dir().join(format!("carma_abort_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    // A long pre-roll so the abort lands well inside it.
    engine.recording_offset = 240_000;
    engine.start(&path).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!engine.capture_started(), "still in pre-roll");
    assert!(path.exists(), "the recorder opens its file at start");

    engine.abort_take().unwrap();
    assert!(!engine.status().recording, "abort must stop the take");
    assert_eq!(engine.status().written_frames, 0);
    assert!(
        !path.exists(),
        "an aborted take must leave no WAV file on disk"
    );

    // Aborting again is a no-op.
    assert!(engine.abort_take().is_ok());

    // A fresh take on the same engine records normally: the abort fully
    // cleared the take state.
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "the fresh take must record"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop().unwrap();
    assert!(path.exists(), "a finalized take leaves its WAV");
    let h = read_wav_header(&path).unwrap();
    assert!(h.num_frames > 0, "the fresh take must have recorded frames");

    std::fs::remove_file(&path).ok();
}

#[test]
fn disk_full_yields_partial_wav_and_surfaces_error() {
    ensure_catalog();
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
    ensure_catalog();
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
    engine.wait_for_stop_with_beats(&rx, None, None);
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
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
        count_off: ClickTone {
            frequency_hz: 220.0,
            gain: 0.8,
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

#[test]
fn count_off_pre_roll_delays_recording_but_click_plays_through() {
    ensure_catalog();
    use metronome::{ClickLine, ClickLineConfig, ClickTone};

    // 120 bpm → 24000-frame period. Two bars of source; one bar (4 beats)
    // is the count-off pre-roll that must be cut from the recorded take.
    let total = 8 * 24_000;
    let offset = 4 * 24_000;
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(BurstSource::new(total)),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    engine.recording_offset = offset;
    engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
        enabled: true,
        count_off_bars: 1,
        bpm: 120.0,
        numerator: 4,
        first_beat: ClickTone {
            frequency_hz: 880.0,
            gain: 0.8,
        },
        other_beats: ClickTone {
            frequency_hz: 440.0,
            gain: 0.6,
        },
        count_off: ClickTone {
            frequency_hz: 220.0,
            gain: 0.8,
        },
    })));

    let path = std::env::temp_dir().join(format!("carma_countoff_{}.wav", std::process::id()));
    // `start` honors the engine's count-off offset, mirroring the CLI take.
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames < total - offset - 2048 {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let recorded = engine.status().written_frames;
    engine.stop().unwrap();

    // The take excludes the count-off bar: about total - offset, not the
    // full source length.
    assert!(
        (total - offset).abs_diff(recorded) <= 2048,
        "count-off must be cut from the take, recorded {recorded} (total {total}, offset {offset})"
    );

    // The sink carried clicks for the whole session, including the
    // count-off beats the performer hears but that never enter the WAV.
    let stream = records.lock().unwrap().clone();
    assert_eq!(
        stream.len() / CHANNELS,
        total as usize,
        "sink must play the full session window"
    );
    for k in 0..8 {
        let head = mono(&stream, k * 24_000, 2_400);
        assert!(
            head.iter().any(|x| x.abs() > 1e-3),
            "beat {k} must reach the sink"
        );
    }

    std::fs::remove_file(&path).ok();
}

#[test]
fn take_mix_clip_starts_after_the_count_off_pre_roll() {
    ensure_catalog();
    // The take-mix wiring a `plan_record` produces: the click line (with a
    // count-off) and a clip wrapped in [`playback::TakeClipLine`] by the
    // count-off offset, so the clip's first frame lands on the take's first
    // recorded frame instead of sounding under the count-off clicks at
    // session frame 0. No loop sections here, so the take clip is a pure
    // count-off delay with a linear walk.
    use playback::TakeClipLine;

    // 120 bpm → 24000-frame beat period; one whole-bar count-off (4 beats)
    // is 4 × 24000 = 96000 frames. The clip is a constant DC source at 0.5
    // so its presence in the sink is unambiguous: silent before the offset,
    // DC after.
    struct DcLine(f32);
    impl interfaces::PlaybackSource for DcLine {
        fn render(&mut self, _position: u64, out: &mut [f32]) {
            out.fill(self.0);
        }
    }

    let total = 6 * 24_000; // 3 bars of 4 beats
    let offset = 4 * 24_000;
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(BurstSource::new(total)),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    engine.recording_offset = offset;
    engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
        enabled: true,
        count_off_bars: 1,
        bpm: 120.0,
        numerator: 4,
        first_beat: ClickTone {
            frequency_hz: 880.0,
            gain: 0.8,
        },
        other_beats: ClickTone {
            frequency_hz: 440.0,
            gain: 0.6,
        },
        count_off: ClickTone {
            frequency_hz: 220.0,
            gain: 0.8,
        },
    })));
    engine.add_playback(Box::new(TakeClipLine::new(
        Box::new(DcLine(0.5)),
        vec![],
        offset,
    )));

    let path = std::env::temp_dir().join(format!("carma_takemix_{}.wav", std::process::id()));
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // Wait for the take to capture every source frame: the sink total below is
    // asserted exactly, and the worker checks `stop` only between windows, so
    // stopping before the source is drained would cut unread frames from the
    // sink (and the WAV) under thread starvation.
    while engine.status().written_frames < total - offset {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop().unwrap();

    let stream = records.lock().unwrap().clone();
    assert_eq!(stream.len() / CHANNELS, total as usize);

    // Before the offset, a mid-gap window (clear of any click beat) holds no
    // clip DC: the clip must not sound during the count-off. Clicks land at
    // frames 0, 24000, 48000, 72000 (60 ms each), so a window between them
    // is clean.
    let gap = mono(&stream, 36_000, 4_000);
    assert!(
        gap.iter().all(|&x| x.abs() < 1e-3),
        "clip must be silent in the count-off gap"
    );

    // After the offset, a mid-gap window (clear of any click beat) carries
    // the clip's DC level: clicks continue every 24000 frames past the
    // offset, sampling between them.
    let after = mono(&stream, (offset + 4_000) as usize, 4_000);
    assert!(
        after.iter().all(|&x| (x - 0.5).abs() < 1e-6),
        "clip must be audible from the take's first recorded frame"
    );

    std::fs::remove_file(&path).ok();
}

#[test]
fn take_mix_loops_the_bed_and_click_inside_the_loop_section() {
    ensure_catalog();
    // The take-mix wiring a `plan_record` produces when the document has an
    // enabled `playback.loops` region: every clip rides a
    // [`playback::TakeClipLine`] so the bed wraps at the loop's seam instead
    // of playing once.
    use playback::TakeClipLine;

    // 120 bpm → 24000-frame period; a 4-beat loop section [0, 4×24000).
    // Count-off = 0 (no pre-roll) so the take loops from the first frame.
    let total = 3 * 4 * 24_000; // 3 laps through the 4-beat section.
    let section = playback::LoopSection {
        start: 0,
        end: 4 * 24_000,
        passes: None,
    };
    // A clip whose DC level alternates to reveal the wrap: DC 0.5 in the
    // section's first half (beat 0..2), DC 0.25 in the second (beat 2..4).
    struct TwoToneLine;
    impl interfaces::PlaybackSource for TwoToneLine {
        fn render(&mut self, position: u64, out: &mut [f32]) {
            let beat = (position / 24_000) % 4;
            out.fill(if beat < 2 { 0.5 } else { 0.25 });
        }
    }

    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(BurstSource::new(total)),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    engine.add_playback(Box::new(TakeClipLine::new(
        Box::new(TwoToneLine),
        vec![section],
        0, // no count-off
    )));

    let path = std::env::temp_dir().join(format!("carma_takemixloop_{}.wav", std::process::id()));
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    // Drain every source frame before stopping (see the takemix test): the
    // sink total below is asserted exactly.
    while engine.status().written_frames < total {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop().unwrap();

    let stream = records.lock().unwrap().clone();
    assert_eq!(stream.len() / CHANNELS, total as usize);

    // The bed folds: beat 0..2 of every lap is DC 0.5, beat 2..4 is DC 0.25,
    // including across the seam (lap 2 beat 0 still 0.5).
    let beat2_lap2 = mono(&stream, (2 * 4 * 24_000 + 8_000) as usize, 1_000);
    assert!(
        beat2_lap2.iter().all(|&x| (x - 0.5).abs() < 1e-6),
        "lap 2 beat 0 must still be the loop's first beat (0.5 DC)"
    );
    // Beat 3 (second half) is DC 0.25 near the end of the section.
    let beat3 = mono(&stream, (3 * 24_000 + 8_000) as usize, 1_000);
    assert!(
        beat3.iter().all(|&x| (x - 0.25).abs() < 1e-6),
        "beat 3 of the section must be DC 0.25"
    );

    std::fs::remove_file(&path).ok();
}

#[test]
fn standalone_metronome_renders_n_bars_to_the_sink_then_stops() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mtr_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("project.json");
    std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{ "alias": "out-main" }]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"bpm":480}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();

    let plan = CarmaEngine::plan_metronome(&file, Some(480.0), true).unwrap();
    let mut engine = plan.engine;
    assert_eq!(engine.sink_frames_played(), 0, "no audio before playing");
    // One 4/4 bar at 480 bpm: beat period 48000×60/480 = 6000 frames, so a
    // bar is 4 × 6000 = 24000 frames.
    engine.run_metronome(plan.line, Some(1), None).unwrap();
    let played = engine.sink_frames_played();
    assert_eq!(
        played, 24_000,
        "a one-bar run must stop exactly at the bar boundary, got {played}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn standalone_metronome_follows_a_tempo_change() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mtrmap_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("project.json");
    std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{ "alias": "out-main" }]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"at":{"beats":0},"bpm":480},{"at":{"beats":2},"bpm":960}],"meter":[{"at":{"beats":0},"numerator":4}]}"#,
        )
        .unwrap();

    let plan = CarmaEngine::plan_metronome(&file, None, true).unwrap();
    let mut engine = plan.engine;
    // One 4/4 bar = beats 0..4: beats 0-1 at 480 bpm (6000 frames each),
    // beat 2 onward at 960 bpm (3000 frames each). The bar ends at beat 4:
    // 2×6000 + 2×3000 = 18000 frames. A constant 480 would be 24000.
    engine.run_metronome(plan.line, Some(1), None).unwrap();
    let played = engine.sink_frames_played();
    assert_eq!(
        played, 18_000,
        "a one-bar run must follow the tempo change, got {played}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

// --- Track playback (ticket 01): clip sessions and takes with clips ---

/// Frames → audio ticks at the canonical 282240000 ticks_per_second.
fn ticks(frames: u64) -> u64 {
    frames * 5880
}

/// Writes a constant-amplitude 48k 24-bit stereo WAV fixture `frames`
/// long at `value` per channel.
fn write_constant_wav(path: &Path, frames: usize, value: f32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16).unwrap();
    let mut left = frames;
    while left > 0 {
        let n = left.min(4096);
        let mut buf = Vec::with_capacity(n * 2);
        for _ in 0..n {
            buf.extend_from_slice(&[value, value]);
        }
        r.push(&buf).unwrap();
        left -= n;
    }
    r.finalize().unwrap();
}

/// A project with one source, one track with one clip (at `start_frames`
/// for `length_frames` at `gain`) and a Master bus to the "out-main"
/// output port, plus the ports surface.
fn write_clip_project(dir: &Path, source: &str, start_frames: u64, length_frames: u64, gain: f64) {
    std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "{source}" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "id": "g-1", "value": {gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                ticks(start_frames),
                ticks(length_frames)
            ),
        )
        .unwrap();
}

#[test]
fn playback_plan_runs_the_clip_session_into_the_sink() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_planplay_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_clip_project(&dir, "media/tone.wav", 0, 48_000, 0.5);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 1, "one clip resolves to one line");
    let mut engine = plan.engine;
    assert_eq!(
        engine.sink_frames_played(),
        0,
        "nothing plays before the session"
    );

    engine.run_playback(plan.lines).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() < 1000 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let played = engine.sink_frames_played();
    let position = engine.session_frames();
    assert!(played > 1000, "the sink must receive frames, got {played}");
    assert!(
        position > 1000,
        "the session clock must grow, got {position}"
    );

    engine.stop_playback();
    assert!(
        engine.session_frames() >= position,
        "stopping settles the session clock"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_mixes_clip_content_at_gain_with_silence_before_position() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_playcontent_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A constant 0.25 clip: at position 1 s (48000 frames), 0.5 s long,
    // gain 0.5 → the sink must hold silence for the first second, then
    // 0.125 until 1.5 s.
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_clip_project(&dir, "media/tone.wav", 48_000, 24_000, 0.5);
    let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let built = playback::build_lines(&config, &dir, None).unwrap();

    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    engine.run_playback(built.lines).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() < 74_000 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop_playback();

    let stream = records.lock().unwrap().clone();
    let frames = stream.len() / CHANNELS;
    assert!(
        frames >= 72_000,
        "must render past the clip end, got {frames}"
    );
    assert!(
        mono(&stream, 0, 47_000).iter().all(|x| x.abs() < 1e-6),
        "the sink must stay silent for 1 s before the clip"
    );
    let region = mono(&stream, 48_000, 24_000);
    for (i, x) in region.iter().enumerate() {
        assert!(
            (x - 0.125).abs() < 1e-3,
            "clip frame {i} must reach the sink at the gain: {x}"
        );
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pause_freezes_the_session_clock_and_resume_continues_it() {
    ensure_catalog();
    // A bare engine with zero lines: the clock still advances (a silent,
    // legal playback session), which is enough to observe pause/resume.
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| Err(RecorderError::Io("unused".into()))),
    );
    engine.run_playback(Vec::new()).unwrap();

    // Let the clock advance past zero.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() < 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let before = engine.session_frames();

    // Pause: the clock must freeze. The worker checks the pause flag once per
    // render window, so an in-flight window can complete (up to one quantum)
    // after `pause_playback` returns; wait for the clock to settle, then assert
    // it stays frozen from the settled position.
    engine.pause_playback();
    let pause_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut settled = engine.session_frames();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(2));
        let now = engine.session_frames();
        if now == settled {
            break;
        }
        assert!(
            std::time::Instant::now() < pause_deadline,
            "paused clock never settles"
        );
        settled = now;
    }
    // The agreed pause fade-out draws the last 0.05 s (2400 frames at
    // 48 kHz) before the session truly freezes.
    let fade_frames = (0.05 * SAMPLE_RATE as f64) as u64;
    assert!(
        settled <= before + interfaces::QUANTUM as u64 + fade_frames,
        "pause must settle after the in-flight window and the fade-out"
    );
    std::thread::sleep(std::time::Duration::from_millis(120));
    assert_eq!(
        engine.session_frames(),
        settled,
        "paused playback must not advance the session clock"
    );
    assert!(engine.is_paused());

    // Resume: the clock continues from the frozen position. As with the pause
    // settling, a resume window may be in flight by the time the position is
    // read, so the observed position must not jump ahead more than one window.
    engine.resume_playback();
    assert!(!engine.is_paused());
    let after_resume = engine.session_frames();
    assert!(
        after_resume <= settled + interfaces::QUANTUM as u64,
        "resume starts from the frozen position"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() <= settled {
        assert!(
            std::time::Instant::now() < deadline,
            "resumed playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        engine.session_frames() > before,
        "resume must continue past the frozen position"
    );

    engine.stop_playback();
}

#[test]
fn stop_while_paused_leaves_the_next_session_unpaused() {
    ensure_catalog();
    // `paused` is only meaningful while a worker is alive: a session stopped
    // from a paused state must not leak the flag into the next run on the
    // same engine.
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| Err(RecorderError::Io("unused".into()))),
    );
    engine.run_playback(Vec::new()).unwrap();
    engine.pause_playback();
    assert!(engine.is_paused());
    engine.stop_playback();

    // A second session on the same engine starts unpaused and advances.
    engine.run_playback(Vec::new()).unwrap();
    assert!(
        !engine.is_paused(),
        "new session inherited the stale pause flag"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() < 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop_playback();
}

// --- Transport: send move (position parsing/resolution, live jump) ---

/// A minimal project with 480 bpm in 4/4 (a 6000-frame beat, a 24000-frame
/// bar) so musical positions resolve fast and exactly.
fn write_move_project(dir: &std::path::Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "metronome": { "enabled": false },
  "tempo": [ {"bpm": 480} ],
  "meter": [ {"numerator": 4} ]
}"#,
    )
    .unwrap();
}

#[test]
fn parse_move_position_accepts_absolute_frames_and_musical_positions() {
    ensure_catalog();
    use crate::plan::MovePosition;
    assert_eq!(
        CarmaEngine::parse_move_position("100000").unwrap(),
        MovePosition::Frame(100_000)
    );
    // A bare integer is an absolute frame, not a bar.
    assert_eq!(
        CarmaEngine::parse_move_position("3").unwrap(),
        MovePosition::Frame(3)
    );
    assert_eq!(
        CarmaEngine::parse_move_position(" 3.2 ").unwrap(),
        MovePosition::Musical {
            bar: 3,
            beat: 2,
            subdiv: None,
        }
    );
    assert_eq!(
        CarmaEngine::parse_move_position("3.2.1").unwrap(),
        MovePosition::Musical {
            bar: 3,
            beat: 2,
            subdiv: Some(1),
        }
    );
    for bad in ["", "banana", "3.", ".2", "0.2", "3.0", "3.2.0", "3.2.1.1"] {
        assert!(CarmaEngine::parse_move_position(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn resolve_move_resolves_a_musical_position_to_its_sample_frame() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_move_res_%{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_move_project(&dir);
    let project = dir.join("project.json");

    // 480 bpm in 4/4: a 6000-frame beat, a 24000-frame bar.
    let _ = CarmaEngine::resolve_move(&crate::plan::MovePosition::Frame(1234), &project).unwrap();
    assert_eq!(
        CarmaEngine::resolve_move(&CarmaEngine::parse_move_position("3.2").unwrap(), &project)
            .unwrap(),
        2 * 24_000 + 6000
    );
    assert_eq!(
        CarmaEngine::resolve_move(
            &CarmaEngine::parse_move_position("3.2.1").unwrap(),
            &project
        )
        .unwrap(),
        2 * 24_000 + 6000
    );
    // Subdiv 2 is a quarter beat into the beat (the beat is a 4-part grid).
    assert_eq!(
        CarmaEngine::resolve_move(
            &CarmaEngine::parse_move_position("3.2.2").unwrap(),
            &project
        )
        .unwrap(),
        2 * 24_000 + 6000 + 6000 / 4
    );
}

#[test]
fn jump_playback_rebases_the_live_session_to_the_moved_frame() {
    ensure_catalog();
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| Err(RecorderError::Io("unused".into()))),
    );
    engine.run_playback(Vec::new()).unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() < 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Jump far forward: the session position must land at (and then grow
    // from) the moved frame, never loop back to the old position.
    let target = 500_000u64;
    engine.jump_playback(target).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() < target {
        assert!(
            std::time::Instant::now() < deadline,
            "session never reached the moved frame"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let after_jump = engine.session_frames();
    assert!(after_jump >= target, "jump landed at {after_jump}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() <= after_jump {
        assert!(
            std::time::Instant::now() < deadline,
            "session stopped advancing after the jump"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // A jump on a looped session folds the moved frame into the section.
    engine.stop_playback();
}

#[test]
fn jump_playback_errors_when_no_session_is_playing() {
    ensure_catalog();
    let records = Arc::new(Mutex::new(Vec::new()));
    let engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| Err(RecorderError::Io("unused".into()))),
    );
    assert!(engine.jump_playback(99).is_err(), "idle engine must refuse");
}

#[test]
fn jump_playback_folds_a_looped_session_from_the_moved_frame() {
    ensure_catalog();
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| Err(RecorderError::Io("unused".into()))),
    );
    engine.set_loop_sections(vec![playback::LoopSection {
        start: 0,
        end: 4_128,
        passes: None,
    }]);
    engine.run_playback(Vec::new()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.session_frames() < 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Jump to an absolute frame far past the section end: position keeps
    // cycling inside the section, folding the moved frame as usual.
    engine.jump_playback(100_000).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut saw_past_section = false;
    while std::time::Instant::now() < deadline {
        let p = engine.session_frames();
        assert!(
            p < 4_128,
            "position must stay folded inside the loop, got {p}"
        );
        if p > 500 {
            saw_past_section = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(saw_past_section, "looped session did not advance");
    engine.stop_playback();
}

#[test]
fn take_mixes_click_and_clip_into_the_sink_but_the_wav_stays_pure_input() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_takemixpure_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in-mono" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "out-main"}}
  }},
  "tempo": [{{"at": {{"beats": 0}}, "bpm": 120.0}}],
  "meter": [{{"at": {{"beats": 0}}, "numerator": 4, "denominator": 4}}],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
            ticks(0),
            ticks(48_000)
        ),
    )
    .unwrap();

    let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let mut built = playback::build_lines(&config, &dir, None).unwrap();
    assert_eq!(built.lines.len(), 1);

    // Two seconds of 1 kHz input at 120 bpm: four beats, one clip.
    let total = 8 * 24_000;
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
        bpm: 120.0,
        numerator: 4,
        first_beat: ClickTone {
            frequency_hz: 880.0,
            gain: 0.8,
        },
        other_beats: ClickTone {
            frequency_hz: 440.0,
            gain: 0.6,
        },
        count_off: ClickTone {
            frequency_hz: 220.0,
            gain: 0.8,
        },
    })));
    engine.add_playback(built.lines.remove(0));

    let path = std::env::temp_dir().join(format!("carma_takemixpure_{}.wav", std::process::id()));
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // Drain every source frame before stopping (the sink and WAV totals below
    // are asserted exactly; stopping early would cut unread frames from both
    // when the worker is descheduled).
    while engine.status().written_frames < total {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop().unwrap();

    // The sink carried both lines: the clip's constant at its own frames
    // and the clicks on top of it at every beat.
    let stream = records.lock().unwrap().clone();
    assert_eq!(stream.len() / CHANNELS, total as usize);
    // Between beat 0's click (0..2400) and beat 1 (24000) the sink holds
    // only the clip: 0.25 untouched.
    let gap = mono(&stream, 12_000, 1000);
    assert!(
        gap.iter().all(|x| (x - 0.25).abs() < 1e-4),
        "the clip must play between clicks"
    );
    for k in 0..4 {
        let head = mono(&stream, k * 24_000, 2_400);
        assert!(
            head.iter().any(|x| *x > 0.4),
            "beat {k} must add its click to the clip"
        );
    }

    // The take's WAV holds only the captured 1 kHz input: neither the
    // click nor the clip may leak into the recording.
    let wav = read_wav_samples(&path);
    assert_eq!(wav.len(), total as usize * CHANNELS);
    for (f, &sample) in wav.iter().enumerate() {
        let frame = (f / CHANNELS) as f64;
        let expected =
            (2.0 * std::f64::consts::PI * 1000.0 * frame / SAMPLE_RATE as f64).sin() as f32;
        assert!(
            (sample - expected).abs() < 1e-4,
            "frame {f} is not the pure input signal (clip or click leaked?)"
        );
    }

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn plan_record_fails_fast_when_a_clip_source_is_missing() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_planmiss_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_clip_project(&dir, "media/missing.wav", 0, 48_000, 1.0);
    // The project has no metronome and no input port except the fake
    // surface's; the missing clip source must fail the take before any
    // input port or route check matters.
    std::fs::write(
        dir.join("project.json"),
        std::fs::read_to_string(dir.join("project.json"))
            .unwrap()
            .replacen(
                "\"ports\": { \"outputs\":",
                "\"ports\": { \"inputs\": [ { \"alias\": \"in-mono\" } ], \"outputs\":",
                1,
            ),
    )
    .unwrap();

    let err = match CarmaEngine::plan_record(&dir.join("project.json"), None, None, true) {
        Ok(_) => panic!("planning must fail on a missing clip source"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("cannot open source file"),
        "must name the missing file: {err}"
    );
    let wavs = std::fs::read_dir(dir.join("media"))
        .map(|it| it.count())
        .unwrap_or(0);
    assert_eq!(wavs, 0, "no take may be written when planning fails");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn plan_record_take_sink_follows_the_clip_route_when_clips_exist() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_planport_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [ { "alias": "in-mono" } ],
    "outputs": [
      { "alias": "out-main" },
      { "alias": "out-other" }
    ]
  },
  "metronome": {
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {"frequency_hz": 880, "gain": 0.8},
    "other_beats": {"frequency_hz": 440, "gain": 0.6},
    "output": {"port": "out-main"}
  },
  "tempo": [{"at": {"beats": 0}, "bpm": 120.0}],
  "meter": [{"at": {"beats": 0}, "numerator": 4, "denominator": 4}],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-other" } } }
  ]
}"#,
    )
    .unwrap();

    // A take has ONE sink and it follows the clip route whenever clips exist
    // (Option A): the metronome output port is only a routing key for a
    // clipless take or the standalone carma metronome, so a click on out-main
    // does not conflict with clips that route to out-other — they share the
    // clip-route sink.
    let plan = CarmaEngine::plan_record(&dir.join("project.json"), None, None, true)
        .unwrap_or_else(|e| panic!("a take with clips must plan: {e}"));
    assert_eq!(
        plan.engine.wired_output_port().as_deref(),
        Some("out-other"),
        "the take sink follows the clip route, not the metronome port"
    );
    assert_eq!(
        plan.engine.playback_line_count(),
        2,
        "take bed is the click + the clip"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn standalone_metronome_bpm_override_forces_a_steady_tempo() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mtrbpm_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("project.json");
    std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{ "alias": "out-main" }]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"at":{"beats":0},"bpm":480},{"at":{"beats":2},"bpm":960}],"meter":[{"at":{"beats":0},"numerator":4}]}"#,
        )
        .unwrap();

    // --bpm 480 overrides the tempo map (ignoring the 960 change) while the
    // meter map is kept: a one-bar run is 4×6000 = 24000 frames.
    let plan = CarmaEngine::plan_metronome(&file, Some(480.0), true).unwrap();
    let mut engine = plan.engine;
    engine.run_metronome(plan.line, Some(1), None).unwrap();
    let played = engine.sink_frames_played();
    assert_eq!(
        played, 24_000,
        "--bpm must ignore the tempo map's change, got {played}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

// --- Loop regions (ticket 03): looping sections on playback sessions ---

/// A per-frame-distinct ramp WAV: `value * ((i mod period) / period)`, so
/// any seam restart, gap or drift in the sink shows as a value mismatch.
fn write_pattern_wav(path: &Path, frames: usize, period: usize, value: f32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16).unwrap();
    let mut left = frames;
    let mut i = 0usize;
    while left > 0 {
        let n = left.min(4096);
        let mut buf = Vec::with_capacity(n * 2);
        for _ in 0..n {
            let v = value * ((i % period) as f32 / period as f32);
            buf.extend_from_slice(&[v, v]);
            i += 1;
        }
        r.push(&buf).unwrap();
        left -= n;
    }
    r.finalize().unwrap();
}

/// The canonical clip project plus a `playback.loops` block (in tick
/// units: 5880 ticks = 1 frame).
fn write_clip_project_loops(
    dir: &Path,
    source: &str,
    start_frames: u64,
    length_frames: u64,
    gain: f64,
    loops_json: &str,
) {
    std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "{source}" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "id": "g-1", "value": {gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {loops_json} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                // The loop block uses the same frame-based tick mapping
                // helper as the clips, so both stay readable in frames.
                ticks(start_frames),
                ticks(length_frames)
            ),
        )
        .unwrap();
}

/// A `playback.loops[]` entry in tick units for
/// [`write_clip_project_loops`] (5880 ticks = 1 frame).
fn loop_entry(start_frames: u64, end_frames: u64, count: &str, enabled: bool) -> String {
    format!(
            "{{ \"start\": {{ \"audio\": {} }}, \"end\": {{ \"audio\": {} }}, \"repeat_count\": \"{count}\", \"enabled\": {enabled} }}",
            ticks(start_frames),
            ticks(end_frames)
        )
}

#[test]
fn playback_forever_loop_cycles_the_region_exactly_with_no_drift_or_gap() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_loopfill_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A 0.125 s region filled by one clip; source is a per-frame ramp so
    // any gap or drift shows as a value mismatch.
    write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
    write_clip_project_loops(
        &dir,
        "media/tone.wav",
        0,
        6000,
        1.0,
        &loop_entry(0, 6000, "forever", true),
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();

    // Let several laps render (>= 1 s) and sample the reported position
    // while playing: it must stay inside the section's range, cycling.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut reported = Vec::new();
    loop {
        let played = engine.sink_frames_played();
        reported.push(engine.session_frames());
        if played >= 48_000 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled at {played}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let played = engine.sink_frames_played();
    engine.stop_playback();

    assert!(
        played >= 48_000,
        "sink must receive several laps, got {played}"
    );
    assert!(
        reported.iter().all(|&p| p < 6000),
        "reported position must cycle inside the section: {reported:?}"
    );

    // The sink is the folded content: frame f of the region = source
    // frame f mod 6000, lap after lap; the frame right after the seam is
    // source frame 0 (no gap, no extra silence) and the whole stream
    // matches the pattern with no drift. Re-run the session over a
    // RecordingSink to assert the exact stream.
    let expect = |f: u64| (f % 6000) as f32 / 6000.0;
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let sections = playback::resolve_loops(&config).unwrap();
    engine.set_loop_sections(sections.clone());
    let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
    engine.run_playback(built.lines).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() < 24_000 {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop_playback();
    let stream = records.lock().unwrap().clone();
    let frames = stream.len() / CHANNELS;
    assert!(
        frames >= 24_000,
        "must render a full lap plus, got {frames}"
    );
    for f in 0..frames {
        let want = expect(f as u64);
        assert!(
            (stream[f * CHANNELS] - want).abs() < 1e-3
                && (stream[f * CHANNELS + 1] - want).abs() < 1e-3,
            "sink frame {f}: {} vs {want}",
            stream[f * CHANNELS]
        );
    }
    assert!(
        (expect(6000) - 0.0).abs() < 1e-9,
        "the seam must restart at source frame 0"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_crossing_clip_stays_continuous_across_the_wrap() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_loopx_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Region [0, 24000); clip at 23000 for 6000 frames crosses the end:
    // folds [0, 5000) carry source 1000..6000 (the tail), folds
    // [23000, 24000) source 0..1000, everything else silent.
    write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
    write_clip_project_loops(
        &dir,
        "media/tone.wav",
        23000,
        6000,
        1.0,
        &loop_entry(0, 24000, "forever", true),
    );

    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let sections = playback::resolve_loops(&config).unwrap();
    engine.set_loop_sections(sections.clone());
    let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
    engine.run_playback(built.lines).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() < 72_000 {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop_playback();

    let stream = records.lock().unwrap().clone();
    let frames = stream.len() / CHANNELS;
    for f in 0..frames {
        let fm = (f as u64) % 24000;
        let want = if fm < 5000 {
            (fm + 1000) as f32 / 6000.0
        } else if fm >= 23000 {
            (fm - 23000) as f32 / 6000.0
        } else {
            0.0
        };
        assert!(
            (stream[f * CHANNELS] - want).abs() < 1e-3,
            "frame {f}: {} vs {want}",
            stream[f * CHANNELS]
        );
    }
    // The wrap itself is continuous within the clip's source: fold 23999
    // holds source 999 and fold 0 source 1000 (no restart of the clip).
    assert!(
        (stream[23_999 * CHANNELS] - 999.0 / 6000.0).abs() < 1e-3
            && (stream[24_000 * CHANNELS] - 1000.0 / 6000.0).abs() < 1e-3,
        "the clip's source must continue across the wrap"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_clip_starting_before_a_section_stays_continuous_across_the_wrap() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_loopbefore_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A section [1000, 6000) forever. The clip starts at 0 (before the
    // section) for 8000 frames, crossing the section end 6000: the wrap is
    // continuous — overhang content source 6000..8000 folds onto the fold
    // positions [1000, 3000), the clip's slice source 3000..6000 plays on
    // [3000, 6000), and source 0..999 renders linearly before the section.
    write_pattern_wav(&dir.join("media/tone.wav"), 8000, 8000, 1.0);
    write_clip_project_loops(
        &dir,
        "media/tone.wav",
        0,
        8000,
        1.0,
        &loop_entry(1000, 6000, "forever", true),
    );

    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let sections = playback::resolve_loops(&config).unwrap();
    engine.set_loop_sections(sections.clone());
    let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
    engine.run_playback(built.lines).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() < 72_000 {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop_playback();

    let stream = records.lock().unwrap().clone();
    let frames = stream.len() / CHANNELS;
    for f in 0..frames {
        // Walk positions [0, 1000) are the pre-section linear lead-in:
        // the clip plays its own content source f. From the section start
        // the loop folds each walk position into the section.
        let want = if f < 1000 {
            f as f32 / 8000.0
        } else {
            let r = 1000 + (f - 1000) % 5000;
            if r < 3000 {
                // Fold positions: the overhang tail source 6000..8000.
                (r + 5000) as f32 / 8000.0
            } else {
                // Linear slice: the clip's own content source 3000..6000.
                r as f32 / 8000.0
            }
        };
        assert!(
            (stream[f * CHANNELS] - want).abs() < 1e-3,
            "frame {f}: {} vs {want}",
            stream[f * CHANNELS]
        );
    }
    // The wrap itself continues the clip's source: fold 5999 (source 5999)
    // then the section head fold 1000 is source 6000 (source r + 5000).
    assert!(
        (stream[5999 * CHANNELS] - 5999.0 / 8000.0).abs() < 1e-3
            && (stream[6000 * CHANNELS] - (1000 + 5000) as f32 / 8000.0).abs() < 1e-3,
        "the clip's source must continue across the wrap: 5999={} (want {}), 6000={} (want {})",
        stream[5999 * CHANNELS],
        5999.0 / 8000.0,
        stream[6000 * CHANNELS],
        (1000 + 5000) as f32 / 8000.0
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_integer_repeat_count_continues_linearly_after_the_section() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_loopn_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Region [0, 2400) for 3 total passes = 7200 frames, then linear.
    write_constant_wav(&dir.join("media/tone.wav"), 2400, 0.25);
    write_clip_project_loops(
        &dir,
        "media/tone.wav",
        0,
        2400,
        1.0,
        &loop_entry(0, 2400, "3", true),
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();

    // After the 3 passes the reported position stops cycling and grows
    // past the section end: wall time ~0.15 s, so 2 s is plenty.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut saw_cycling = false;
    loop {
        let p = engine.session_frames();
        if p > 7200 {
            break;
        }
        if p > 100 && p < 2400 {
            saw_cycling = true;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "position never left the section, last {p}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        saw_cycling,
        "must have cycled inside the section before leaving"
    );
    engine.stop_playback();

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_two_sections_in_document_order_continue_linearly_after() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_loopsecs_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Section A [0, 1200) for 2 passes then B [1200, 2400) for 3 passes:
    // 4 sections' worth = 4800 frames of looping, then the walk is linear.
    write_constant_wav(&dir.join("media/tone.wav"), 1200, 0.25);
    write_clip_project_loops(
        &dir,
        "media/tone.wav",
        0,
        1200,
        1.0,
        &format!(
            "{}, {}",
            loop_entry(0, 1200, "2", true),
            loop_entry(1200, 2400, "3", true)
        ),
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();

    // 2*1200 + 3*1200 = 6000 frames of looping (~0.125 s); after that the
    // reported position grows linearly past 6000.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if engine.session_frames() > 6000 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "sections never finished",
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop_playback();

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_take_ignores_loop_regions_and_renders_clips_linearly() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_looptake_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in-mono" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
            ticks(48_000),
            ticks(60_000),
            loop_entry(0, 2400, "forever", true)
        ),
    )
    .unwrap();

    // A 2.5 s take: the clip at 1 s must play at its absolute position
    // (60 s long source, looped region be damned) — the sink stays silent
    // for the first second and holds the clip after.
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(BurstSource::new(2 * 48_000 + 20_000)),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    let path = std::env::temp_dir().join(format!("carma_looptake_{}.wav", std::process::id()));
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames < 100_000 {
        assert!(std::time::Instant::now() < deadline, "take worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop().unwrap();

    let stream = records.lock().unwrap().clone();
    let frames = stream.len() / CHANNELS;
    for f in 0..((48_000 + 1000) as usize).min(frames) {
        let want = if f < 48_000 {
            0.0
        } else {
            let fm = (f - 48_000) as u64;
            fm as f32 / 6000.0
        };
        assert!(
            (stream[f * CHANNELS] - want).abs() < 1e-3,
            "take frame {f}: {} vs {want}",
            stream[f * CHANNELS]
        );
    }

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn count_off_splits_straddling_block_with_sample_accuracy() {
    ensure_catalog();
    // recording_offset = 1500 is NOT a multiple of QUANTUM (1024): block 1
    // covers [1024, 2048), straddling 1500. Capture must start at exact frame
    // 1500 (548 frames from that block + remaining blocks), not skip to 2048.
    let total = 4096u64;
    let offset = 1500u64;
    let mut engine = CarmaEngine::with_parts(
        Box::new(BurstSource::new(total)),
        Box::new(audio_io::FakeOutputSink::new()),
        Box::new(|path| {
            let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    );
    engine.recording_offset = offset;
    let path = std::env::temp_dir().join(format!("carma_split_{}.wav", std::process::id()));
    engine.start(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames < total - offset {
        assert!(std::time::Instant::now() < deadline, "worker stalled");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    engine.stop().unwrap();
    assert_eq!(
        engine.status().written_frames,
        total - offset,
        "capture must start on exact recording_offset frame"
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn plan_playback_honors_playback_start_position() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_pbstart_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.5);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [{{
    "id": "trk-1",
    "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
    "clips": [{{
      "id": "c1",
      "position": {{ "audio": 0 }},
      "length": {{ "audio": {} }},
      "content": {{ "source": "src-1", "offset": 0 }}
    }}]
  }}],
  "playback": {{ "start": {{ "audio": {} }}, "loops": [] }},
  "buses": [{{ "id": "bus-master", "channel": {{ "output": {{ "port": "out-main" }} }} }}]
}}"#,
            ticks(96_000),
            ticks(48_000)
        ),
    )
    .unwrap();

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    let pos = engine.session_frames();
    assert!(
        pos >= 48_000,
        "playback must seed clock from playback.start.audio (48000), got {pos}"
    );
    engine.stop_playback();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn render_quantum_renders_deterministically_through_shared_mixer() {
    ensure_catalog();
    struct DcLine(f32);
    impl interfaces::PlaybackSource for DcLine {
        fn render(&mut self, _position: u64, out: &mut [f32]) {
            out.fill(self.0);
        }
    }
    let mut engine = CarmaEngine::new();
    engine.add_playback(Box::new(DcLine(0.25)));
    engine.add_playback(Box::new(DcLine(0.5)));
    let mut out = vec![0.0f32; 16 * CHANNELS];
    engine.render_quantum(0, &mut out);
    assert!(out.iter().all(|&s| (s - 0.75).abs() < 1e-6));
}

/// The click onset frames in a rendered stream: a sample above `eps` that
/// follows at least one full click length (2400 frames = 50 ms) of silence.
/// Grouping by that silence gap coalesces a click's decaying 1 kHz tone
/// (whose low-amplitude zero-crossings would otherwise look like many onsets)
/// back into one grid pulse.
fn click_onsets(stream: &[f32], eps: f32) -> Vec<u64> {
    let ch = CHANNELS;
    let mut onsets = Vec::new();
    let mut last_signal: i64 = -100_000;
    for f in 0..stream.len() / ch {
        let audible = stream[f * ch].abs() > eps || stream[f * ch + 1].abs() > eps;
        if audible {
            if f as i64 - last_signal > 2400 {
                onsets.push(f as u64);
            }
            last_signal = f as i64;
        }
    }
    onsets
}

#[test]
fn plan_record_click_line_rebases_live_from_a_new_tempo_map() {
    ensure_catalog();
    use interfaces::{MeterChange, TempoChange};
    let dir = std::env::temp_dir().join(format!("carma_liveapply_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("project.json");
    std::fs::write(
        &file,
        r#"{"ports":{"inputs":[{ "alias": "in-1" }],"outputs":[{ "alias": "out-main" }]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
    )
    .unwrap();

    let plan = CarmaEngine::plan_record(&file, None, None, true).unwrap();
    let mut engine = plan.engine;

    // A live tempo change mid-take: the session clock is at beat 2 (48000
    // frames). Re-grid at 100 bpm from that beat.
    engine.clock.lock().unwrap().advance(48_000);
    assert_eq!(
        engine.apply_tempo_meter(
            &[TempoChange {
                at_beat: 0,
                bpm: 100.0
            }],
            &[MeterChange {
                at_beat: 0,
                numerator: 4
            }],
        ),
        Ok(())
    );

    // Render the take window through the shared mixer (the same path the
    // record worker uses) and check the click onsets: beats 0..2 keep the
    // 120 bpm grid (0, 24000, 48000), then beat 3 onward fall at 100 bpm from
    // the anchored beat (48000 + 28800 = 76800, ...) — so the embedded grid
    // is exactly the rebased one, and the swap reached the renderer.
    let total = 6 * 24_000;
    let mut out = vec![0.0f32; total * CHANNELS];
    engine.render_quantum(0, &mut out);
    let onsets = click_onsets(&out, 1e-3);
    let expected = [0u64, 24_000, 48_000, 76_800, 105_600, 134_400];
    assert_eq!(
        onsets.len(),
        expected.len(),
        "six beats on the rebased grid, got {onsets:?}"
    );
    // Each click's first sample is the sine's zero-crossing, so the onset
    // lands one frame after the beat start; accept that one-frame shift.
    for (found, want) in onsets.iter().zip(expected.iter()) {
        assert!(
            (*found as i64 - *want as i64).abs() <= 1,
            "beat start {want}, observed {found}"
        );
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn live_tempo_apply_is_a_noop_without_a_click_line_but_errors_on_a_bad_map() {
    ensure_catalog();
    use interfaces::{MeterChange, TempoChange};
    // A playback session has no metronome line: live apply is a silent no-op.
    let mut engine = CarmaEngine::new();
    assert_eq!(
        engine.apply_tempo_meter(
            &[TempoChange {
                at_beat: 0,
                bpm: 100.0
            }],
            &[MeterChange {
                at_beat: 0,
                numerator: 4
            }],
        ),
        Ok(())
    );
    // With a metronome line present, a malformed new map fails and leaves the
    // old grid intact.
    let shared = std::sync::Arc::new(std::sync::Mutex::new(ClickLine::new(ClickLineConfig {
        enabled: true,
        count_off_bars: 0,
        bpm: 120.0,
        numerator: 4,
        first_beat: ClickTone {
            frequency_hz: 880.0,
            gain: 0.8,
        },
        other_beats: ClickTone {
            frequency_hz: 440.0,
            gain: 0.6,
        },
        count_off: ClickTone {
            frequency_hz: 220.0,
            gain: 0.8,
        },
    })));
    engine.metronome_line = Some(std::sync::Arc::clone(&shared));
    assert!(
        engine
            .apply_tempo_meter(
                &[],
                &[MeterChange {
                    at_beat: 0,
                    numerator: 4
                }]
            )
            .is_err(),
        "an empty new tempo map must fail the apply"
    );
    assert_eq!(
        shared.lock().unwrap().period(),
        24_000.0,
        "the old grid must be left playing on a failed apply"
    );
}

// --- Live re-plan of tracks/clips/gains and playback loops ---

/// A project with two clips (at `0` and `24000`, each `24000` frames long) on
/// one track at `track_gain`, an enabled forever loop `[0, loop_end)`, a
/// constant 0.25 source and a Master bus to out-main.
fn write_replan_project(dir: &Path, track_gain: f64, loop_end: u64) {
    std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }}, {{ "alias": "out-other" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": {track_gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "clip-a", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }},
        {{ "id": "clip-b", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [
    {{ "id": "loop-1", "start": {{ "audio": 0 }}, "end": {{ "audio": {} }}, "repeat_count": "forever", "enabled": true }}
  ] }},
  "buses": [ {{ "id": "bus-master", "channel": {{ "output": {{ "port": "out-main" }} }} }} ]
}}"#,
                ticks(0),
                ticks(24_000),
                ticks(24_000),
                ticks(24_000),
                ticks(loop_end),
            ),
        )
        .unwrap();
}

/// Removes the `clip-b` clip entry from the project document text: clip-b is
/// the last item in the `clips` array, so the entry is dropped together with
/// the trailing comma that precedes it.
fn drop_clip_b(doc: &str) -> String {
    const LINE: &str = r#"        { "id": "clip-b", "position": { "audio": 141120000 }, "length": { "audio": 141120000 }, "content": { "source": "src-1", "offset": 0 } }"#;
    let with_comma = format!(",\n{LINE}");
    let out = if doc.contains(&with_comma) {
        doc.replace(&with_comma, "")
    } else {
        doc.replace(LINE, "")
    };
    assert!(!out.contains("clip-b"), "clip-b must be dropped: {out}");
    out
}

#[test]
fn playback_replan_removed_clip_stops_at_the_boundary_and_others_continue() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_rm_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    write_replan_project(&dir, 1.0, 96_000);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 2, "two clips plan to two lines");
    let mut engine = plan.engine;
    engine.set_loop_sections(vec![]);
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    // Before the edit both clips sound.
    let mut before = vec![0.0f32; 48_000 * CHANNELS];
    engine.render_quantum(0, &mut before);
    assert!(
        (before[1000 * CHANNELS] - 0.25).abs() < 1e-2,
        "clip-a before"
    );
    assert!(
        (before[33_000 * CHANNELS] - 0.25).abs() < 1e-2,
        "clip-b before"
    );

    // Remove clip-b, then re-plan the running session from the document.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    std::fs::write(dir.join("project.json"), drop_clip_b(&doc)).unwrap();
    engine.replan_session().unwrap();

    let mut after = vec![0.0f32; 48_000 * CHANNELS];
    engine.render_quantum(0, &mut after);
    assert!(
        (after[1000 * CHANNELS] - 0.25).abs() < 1e-2,
        "clip-a continues after the re-plan"
    );
    assert!(
        after[33_000 * CHANNELS].abs() < 1e-4,
        "removed clip-b must stop at the boundary: got {}",
        after[33_000 * CHANNELS]
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn take_replan_swaps_the_click_and_clip_bed_from_an_edited_loop() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_take_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    // A metronome-enabled take with two clips and an enabled loop.
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": 0, "first_beat": {{ "frequency_hz": 880, "gain": 0.8 }}, "other_beats": {{ "frequency_hz": 440, "gain": 0.6 }}, "output": {{ "port": "out-main" }} }},
  "tempo": [ {{ "bpm": 120.0 }} ],
  "meter": [ {{ "numerator": 4 }} ],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "clip-a", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }},
        {{ "id": "clip-b", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [
    {{ "id": "loop-1", "start": {{ "audio": 0 }}, "end": {{ "audio": {} }}, "repeat_count": "forever", "enabled": true }}
  ] }},
  "buses": [ {{ "id": "bus-master", "channel": {{ "output": {{ "port": "out-main" }} }} }} ]
}}"#,
            ticks(0),
            ticks(24_000),
            ticks(24_000),
            ticks(24_000),
            ticks(48_000),
        ),
    )
    .unwrap();

    let plan = CarmaEngine::plan_record(&dir.join("project.json"), None, None, true).unwrap();
    let mut engine = plan.engine;
    assert_eq!(
        engine.playback.lock().unwrap().len(),
        3,
        "take bed = click + two clips"
    );

    // Grow the loop and re-plan: the take's click+clip bed is rebuilt from the
    // edited loop end, preserving the shared metronome line handle.
    let metronome_before = engine.metronome_line.clone().unwrap();
    write_replan_project(&dir, 1.0, 96_000);
    engine.replan_session().unwrap();

    assert_eq!(
        engine.playback.lock().unwrap().len(),
        3,
        "re-plan keeps the click + two clip lines in the take bed"
    );
    let metronome_after = engine.metronome_line.clone().unwrap();
    assert!(
        std::ptr::eq(&*metronome_before, &*metronome_after),
        "the click revert handle must survive a re-plan"
    );

    // The tracking sections carried by the click/clip bed (not engine
    // loop_sections, which takes leave empty) adopt the new loop end.
    let sections: Vec<_> = engine.loop_sections.lock().unwrap().clone();
    assert!(
        sections.is_empty(),
        "a take never sets engine loop_sections"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_replan_grows_the_loop_end_into_the_new_region() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_loop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    write_replan_project(&dir, 1.0, 48_000);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();
    assert_eq!(engine.loop_sections.lock().unwrap()[0].end, 48_000);

    // Under the old 1s forever loop, position 72000 wraps back into the clip
    // region: 72000 % 48000 = 24000, the start of clip-b, so it sounds.
    let mut before = vec![0.0f32; 1000 * CHANNELS];
    engine.render_quantum(72_000, &mut before);
    assert!(
        playback::folded_position(&engine.loop_sections.lock().unwrap(), 72_000) == Some(24_000),
        "old loop wraps 72000 back to 24000"
    );
    assert!(
        before.iter().any(|&s| s.abs() > 1e-3),
        "the wrapped-back clip-b still sounds under the old loop"
    );

    // Grow the loop end to 96000 and re-plan: position 72000 now lies inside
    // the grown region, no longer wrapped back, so the fold mapping shows the
    // new region was adopted.
    write_replan_project(&dir, 1.0, 96_000);
    engine.replan_session().unwrap();
    let sections = engine.loop_sections.lock().unwrap().clone();
    assert_eq!(sections[0].end, 96_000, "the new loop end must be adopted");
    assert_eq!(
        playback::folded_position(&sections, 72_000),
        Some(72_000),
        "72000 stays put inside the grown region (no wrap-back)"
    );

    std::fs::remove_dir_all(&dir).ok();
}
#[test]
fn playback_replan_a_gain_change_is_audible_within_one_quantum() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_gain_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    write_replan_project(&dir, 0.5, 96_000);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.set_loop_sections(vec![]);
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    let mut before = vec![0.0f32; 1000 * CHANNELS];
    engine.render_quantum(0, &mut before);
    assert!(
        (before[10 * CHANNELS] - 0.125).abs() < 1e-2,
        "gain 0.5 before"
    );

    // Bump the track gain to 1.0 and re-plan: the new gain is audible in the
    // very next rendered quantum (0.25), no session restart.
    write_replan_project(&dir, 1.0, 96_000);
    engine.replan_session().unwrap();
    let mut after = vec![0.0f32; 1000 * CHANNELS];
    engine.render_quantum(0, &mut after);
    assert!(
        (after[10 * CHANNELS] - 0.25).abs() < 1e-2,
        "gain change lands within one quantum: got {}",
        after[10 * CHANNELS]
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_replan_drains_then_swaps_the_sink_on_a_route_change() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_route_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    write_replan_project(&dir, 1.0, 96_000);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    engine.stop_playback();
    let drained = engine.sink_frames_played();
    assert!(drained > 0, "the old sink must have played windows");

    // Re-route the master bus to a *resolvable* second port and re-plan live:
    // the old sink drains (stops receiving), the new route's sink is swapped
    // in at the next boundary, and the rebuilt plan is what keeps playing.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let doc = doc.replace(
        r#""output": { "port": "out-main" }"#,
        r#""output": { "port": "out-other" }"#,
    );
    assert_ne!(
        doc,
        std::fs::read_to_string(dir.join("project.json")).unwrap(),
        "routing must change"
    );
    std::fs::write(dir.join("project.json"), doc).unwrap();

    assert!(
        engine.replan_session().is_ok(),
        "a resolvable route change must swap the sink live"
    );
    assert_eq!(
        engine.wired_output_port().as_deref(),
        Some("out-other"),
        "the session is wired to the new route after the swap"
    );
    // The fresh sink starts empty: the swap drained the old device rather
    // than continuing onto it.
    assert_eq!(
        engine.sink_frames_played(),
        0,
        "the replacement sink starts clean after the swap"
    );
    assert_eq!(
        engine.playback_line_count(),
        2,
        "the rebuilt plan still holds the clip lines"
    );

    // The new hardware path is the live one: a resumed session plays into the
    // swapped-in sink.
    let lines: Vec<_> = engine.playback.lock().unwrap().drain(..).collect();
    engine.run_playback(lines).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    engine.stop_playback();
    assert!(
        engine.sink_frames_played() > 0,
        "the new route's sink must receive audio after the swap"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_replan_fails_on_an_unresolvable_route_leaving_the_old_plan() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_replan_route_bad_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 96_000, 0.25);
    write_replan_project(&dir, 1.0, 96_000);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    // A route to a port that is not in ports.outputs cannot be resolved: the
    // live apply must fail cleanly and leave the old plan and its sink playing,
    // never silently render through the wrong device.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let doc = doc.replace(
        r#""output": { "port": "out-main" }"#,
        r#""output": { "port": "out-missing" }"#,
    );
    std::fs::write(dir.join("project.json"), doc).unwrap();

    assert!(
        engine.replan_session().is_err(),
        "an unresolvable route must fail the live apply"
    );
    assert_eq!(
        engine.playback_line_count(),
        2,
        "the old plan must keep playing on a failed re-plan"
    );
    assert_eq!(
        engine.wired_output_port().as_deref(),
        Some("out-main"),
        "the wired sink must keep its route on a failed swap"
    );

    std::fs::remove_dir_all(&dir).ok();
}

// --- Automation curve playback (ticket: play automation curves from the doc)

/// Renders a single frame at `position` through the shared offline mixer and
/// returns the stereo pair `(L, R)`.
fn render_frame(engine: &mut CarmaEngine, position: u64) -> (f32, f32) {
    let mut out = [0.0f32; CHANNELS];
    engine.render_quantum(position, &mut out);
    (out[0], out[1])
}

/// Writes a one-clip playback project: a constant `content` bed on `trk-1`
/// routed through the Master bus, at `bpm`, with the track's static gain and
/// the given `automation` member text (an empty string omits the member;
/// otherwise it starts with a comma+newline so it slots in before the closing
/// brace).
fn write_automation_project(
    dir: &Path,
    bed_frames: usize,
    content: f32,
    bpm: f64,
    track_gain: f64,
    automation: &str,
) {
    write_constant_wav(&dir.join("media/tone.wav"), bed_frames, content);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [{{ "at": {{ "beats": 0 }}, "bpm": {bpm} }}],
  "meter": [{{ "at": {{ "beats": 0 }}, "numerator": 4 }}],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": {track_gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]{automation}
}}"#,
            ticks(bed_frames as u64)
        ),
    )
    .unwrap();
}

#[test]
fn playback_automation_linear_gain_curve_renders_at_beat_frames() {
    ensure_catalog();
    // 120 bpm 4/4: beat 0 at frame 0, beat 4 at frame 96000. A linear gain
    // curve 0.5 -> 1.0 over beats 0..4 replaces the track's gain in the
    // offline render: exactly 0.5 at beat 0, 1.0 at beat 4, interpolated
    // between, and sustained after the last point.
    let dir = std::env::temp_dir().join(format!("carma_autogain_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_automation_project(
        &dir,
        6 * 24_000,
        1.0,
        120.0,
        1.0,
        r#",
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ]
      }
    }
  }"#,
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 1, "one clip resolves to one line");
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    assert!(
        (render_frame(&mut engine, 0).0 - 0.5).abs() < 1e-6,
        "beat 0 must carry the first point value"
    );
    assert!(
        (render_frame(&mut engine, 24_000).0 - 0.625).abs() < 1e-6,
        "beat 1 must be a quarter up the ramp"
    );
    assert!(
        (render_frame(&mut engine, 48_000).0 - 0.75).abs() < 1e-6,
        "beat 2 must interpolate at the halfway point"
    );
    assert!(
        (render_frame(&mut engine, 96_000).0 - 1.0).abs() < 1e-6,
        "beat 4 must carry the second point value"
    );
    assert!(
        (render_frame(&mut engine, 120_000).0 - 1.0).abs() < 1e-6,
        "the gain must sustain past the last point"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_hold_curve_jumps_at_the_second_point() {
    ensure_catalog();
    // A hold pair (no `intp` on the second point) keeps the first value
    // through the segment and jumps exactly at the second point's frame:
    // 0.25 up to beat 2 (48000), 1.0 from that frame on.
    let dir = std::env::temp_dir().join(format!("carma_autohold_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_automation_project(
        &dir,
        4 * 24_000,
        1.0,
        120.0,
        1.0,
        r#",
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.25 },
          { "at": { "beats": 2.0 }, "value": 1.0 }
        ]
      }
    }
  }"#,
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();
    assert!(
        (render_frame(&mut engine, 0).0 - 0.25).abs() < 1e-6,
        "the segment before the point holds the first value"
    );
    assert!(
        (render_frame(&mut engine, 23_999).0 - 0.25).abs() < 1e-6,
        "the last frame before the point still holds"
    );
    assert!(
        (render_frame(&mut engine, 48_000).0 - 1.0).abs() < 1e-6,
        "the jump lands exactly on the second point's frame"
    );
    assert!(
        (render_frame(&mut engine, 70_000).0 - 1.0).abs() < 1e-6,
        "the second value sustains after the jump"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_replaces_static_gain_and_leaves_uncovered_tracks_static() {
    ensure_catalog();
    // The `automation` member covers trk-1's gain while trk-1 also keeps a
    // static channel.gain of 2.0: the flat 0.5 curve replaces it (no double
    // application), so the rendered value is 0.5, never 2.0 x 0.5. The
    // uncovered trk-2 (static 0.5) stays on its static value, so the shared
    // Master sum at frame 0 is exactly 0.5 + 0.5 = 1.0.
    let dir = std::env::temp_dir().join(format!("carma_automix_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 2.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    },
    {
      "id": "trk-2",
      "channel": { "gain": { "value": 0.5 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-2",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ],
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 1.0 }, "value": 0.5, "intp": "linear" }
        ]
      }
    }
  }
}"#,
    )
    .unwrap();

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 2);
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();
    // Replaced curve (0.5) + static 0.5. A double-application bug would add
    // trk-1's static 2.0 on top and render 1.5 here.
    assert!(
        (render_frame(&mut engine, 0).0 - 1.0).abs() < 1e-6,
        "the curve must replace the static gain, not stack on it"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_bus_gain_curve_scales_the_mixed_output() {
    ensure_catalog();
    // A bus gain curve 0.5 -> 1.0 (linear) over beats 0..4 scales the mix of
    // the track routed to the bus: with unit track gain, the rendered output
    // is 0.5 at beat 0, 0.75 at beat 2 and 1.0 at beat 4.
    let dir = std::env::temp_dir().join(format!("carma_autobus_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 5 * 24_000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 705600000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ],
  "automation": {
    "buses": {
      "bus-master": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ]
      }
    }
  }
}"#,
    )
    .unwrap();

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();
    assert!(
        (render_frame(&mut engine, 0).0 - 0.5).abs() < 1e-6,
        "bus gain scales the mix at beat 0"
    );
    assert!(
        (render_frame(&mut engine, 48_000).0 - 0.75).abs() < 1e-6,
        "bus gain interpolates at beat 2"
    );
    assert!(
        (render_frame(&mut engine, 96_000).0 - 1.0).abs() < 1e-6,
        "bus gain reaches its peak at beat 4"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_pan_curve_moves_stereo_balance() {
    ensure_catalog();
    // A track pan curve from hard left (-1) at beat 0 to hard right (+1) at
    // beat 4 moves the stereo balance across the beat span: (L, R) =
    // (1, 0) -> (1, 0.5) -> (1, 1) -> (0.5, 1) -> (0, 1).
    let dir = std::env::temp_dir().join(format!("carma_autopan_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_automation_project(
        &dir,
        5 * 24_000,
        1.0,
        120.0,
        1.0,
        r#",
  "automation": {
    "tracks": {
      "trk-1": {
        "pan": [
          { "at": { "beats": 0.0 }, "value": -1.0 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ]
      }
    }
  }"#,
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    let (l, r) = render_frame(&mut engine, 0);
    assert!(
        (l - 1.0).abs() < 1e-6 && (r - 0.0).abs() < 1e-6,
        "hard left at beat 0"
    );
    let (l, r) = render_frame(&mut engine, 24_000);
    assert!(
        (l - 1.0).abs() < 1e-6 && (r - 0.5).abs() < 1e-6,
        "beat 1 pans one-third toward the center (pan -0.5)"
    );
    let (l, r) = render_frame(&mut engine, 48_000);
    assert!(
        (l - 1.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6,
        "center (pan 0) is unity on both channels at beat 2"
    );
    let (l, r) = render_frame(&mut engine, 72_000);
    assert!(
        (l - 0.5).abs() < 1e-6 && (r - 1.0).abs() < 1e-6,
        "beat 3 pans past the center (pan +0.5)"
    );
    let (l, r) = render_frame(&mut engine, 96_000);
    assert!(
        (l - 0.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6,
        "hard right at beat 4"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_tempo_replan_relocates_the_curve_with_the_grid() {
    ensure_catalog();
    // The beat-4 point binds through the same metronome frame math that
    // places the click: at 120 bpm it lands on frame 96000. Editing
    // tempo[0] to 100 bpm and re-planning re-binds it to 4 x 48000 x 60 / 100
    // = 115200, so the gain value follows the new grid and leaves its old
    // frame.
    let dir = std::env::temp_dir().join(format!("carma_autotempo_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_automation_project(
        &dir,
        5 * 24_000,
        1.0,
        120.0,
        1.0,
        r#",
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ]
      }
    }
  }"#,
    );

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();
    assert!(
        (render_frame(&mut engine, 96_000).0 - 1.0).abs() < 1e-6,
        "at 120 bpm beat 4 lands on frame 96000"
    );

    // The document changes tempo to 100 bpm and re-plans the session.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    std::fs::write(
        dir.join("project.json"),
        doc.replace("\"bpm\": 120", "\"bpm\": 100"),
    )
    .unwrap();
    engine.replan_session().unwrap();

    assert!(
        (render_frame(&mut engine, 115_200).0 - 1.0).abs() < 1e-6,
        "at 100 bpm beat 4 lands on the new grid frame (4 x 28800)"
    );
    let old = render_frame(&mut engine, 96_000).0;
    assert!(
        (old - 1.0).abs() > 1e-2,
        "the old frame must no longer carry the point (got {old})"
    );
    assert!(
        (old - 11.0 / 12.0).abs() < 1e-4,
        "the old frame interpolates on the new grid (got {old})"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn take_monitor_mix_applies_automation_curves() {
    ensure_catalog();
    // A `plan_record` take with the metronome disabled wires a clip-only
    // monitor bed; the same offline render path (render_quantum over the
    // planned take) carries the curve values: 0.5 at beat 0, 1.0 at beat 4.
    // No count-off pre-roll exists without a metronome, so take frame ==
    // grid frame and the curve stays in phase with the click grid.
    let dir = std::env::temp_dir().join(format!("carma_autotake_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 5 * 24_000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [ { "alias": "in-mono" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 705600000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ],
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ]
      }
    }
  }
}"#,
    )
    .unwrap();

    let plan = CarmaEngine::plan_record(&dir.join("project.json"), None, None, true)
        .unwrap_or_else(|e| panic!("a clipless-metronome take must plan: {e}"));
    let mut engine = plan.engine;
    assert_eq!(
        engine.playback_line_count(),
        1,
        "with the metronome off the take bed is the clip only"
    );
    assert!(
        (render_frame(&mut engine, 0).0 - 0.5).abs() < 1e-6,
        "the monitor mix carries the curve at beat 0"
    );
    assert!(
        (render_frame(&mut engine, 96_000).0 - 1.0).abs() < 1e-6,
        "the monitor mix carries the curve at beat 4"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_automation_follows_a_looped_section() {
    ensure_catalog();
    // A forever loop [0, 24000) cycles the session; the automation line
    // receives the same folded position as the clip content, so the curve
    // re-triggers with the loop: a linear 0 -> 1 sweep over the beat reads
    // 0.5 at folded frame 12000 on every pass.
    let dir = std::env::temp_dir().join(format!("carma_autoloop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 24_000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [{{ "at": {{ "beats": 0 }}, "bpm": 120.0 }}],
  "meter": [{{ "at": {{ "beats": 0 }}, "numerator": 4 }}],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ],
  "automation": {{
    "tracks": {{
      "trk-1": {{
        "gain": [
          {{ "at": {{ "beats": 0.0 }}, "value": 0.0 }},
          {{ "at": {{ "beats": 1.0 }}, "value": 1.0, "intp": "linear" }}
        ]
      }}
    }}
  }}
}}"#,
            ticks(24_000),
            loop_entry(0, 24_000, "forever", true)
        ),
    )
    .unwrap();

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    // Lap 1 (position 12000), lap 2 (36000 -> folded 12000), lap 3 (60000).
    for position in [12_000u64, 36_000, 60_000] {
        assert!(
            (render_frame(&mut engine, position).0 - 0.5).abs() < 1e-6,
            "position {position} must read the folded frame's curve value"
        );
    }

    std::fs::remove_dir_all(&dir).ok();
}

// --- Live automation capture (ticket 01): send autom during a take ---

/// A one-clip, 120 bpm project with a `trk-1` track and `bus-master` bus, a
/// constant DC bed and no document `automation` (so the live grid is built on
/// first capture). Reused by the live-capture engine scenarios.
fn write_live_capture_project(dir: &Path) {
    write_constant_wav(&dir.join("media/tone.wav"), 6 * 24_000, 1.0);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "inputs": [ { "alias": "in-mono" } ], "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 705600000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();
}

#[test]
fn take_plan_wires_no_automation_capture() {
    ensure_catalog();
    // Takes never capture automation: a take plan wires no live capture
    // session, so the episode is always empty regardless of the bed's document
    // curves. (The daemon refuses `send autom` during a take; the engine has no
    // take-capture path left to call into.)
    let dir = std::env::temp_dir().join(format!("carma_takenoautom_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_live_capture_project(&dir);

    let plan = CarmaEngine::plan_record(&dir.join("project.json"), None, None, true)
        .unwrap_or_else(|e| panic!("take must plan: {e}"));
    let mut engine = plan.engine;
    assert!(
        engine.automation_episode().is_empty(),
        "a take must never gather an automation episode"
    );

    // The take still plays its (static) bed: the document curves bind without
    // any live capture wiring — the constant-1.0 clip renders at unity gain.
    let frame = render_frame(&mut engine, 0).0;
    assert!(
        (frame - 1.0).abs() < 1e-6,
        "take bed must still play, got {frame}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_live_automation_applies_at_the_next_quantum_and_gathers_an_episode() {
    ensure_catalog();
    // `send autom` during a playback session needs no take: the value is
    // swapped into the line's mix at the next quantum, and the move is
    // remembered for an armed stop's merge (the daemon decides whether to
    // merge; the engine just gathers and applies). A 0.5 move at clock 0 is
    // audible in the next rendered quantum; a move at beat 2.25 (frame 54000)
    // glides from the first, and the episode holds both points.
    let dir = std::env::temp_dir().join(format!("carma_playlive_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_live_capture_project(&dir);

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = plan.engine;
    assert_eq!(plan.lines.len(), 1, "one clip plans to one line");
    engine.run_playback(plan.lines).unwrap();
    engine.stop_playback();

    // Session clock at 0: the move lands on beat 0 and the next rendered
    // quantum already carries the swapped mix.
    assert_eq!(
        engine
            .push_playback_automation("tracks.trk-1.gain", 0.5)
            .unwrap(),
        0.0
    );
    let frame = render_frame(&mut engine, 0).0;
    assert!(
        (frame - 0.5).abs() < 1e-6,
        "the playback mix must follow the live value within one quantum, got {frame}"
    );

    // Advance the session clock to beat 2.25 and move again: the episode now
    // gathers both points, exactly the data an armed stop merges.
    engine.clock.lock().unwrap().advance(54_000);
    assert_eq!(
        engine
            .push_playback_automation("tracks.trk-1.gain", 0.7)
            .unwrap(),
        2.25
    );
    let ep = engine.automation_episode();
    let gain = ep
        .iter()
        .find(|(t, _)| t == "tracks.trk-1.gain")
        .cloned()
        .unwrap()
        .1;
    assert_eq!(gain, [(0.0, 0.5), (2.25, 0.7)]);

    std::fs::remove_dir_all(&dir).ok();
}

// --- Midi track playback (midi surface) ---

/// Writes a playback project with one midi track: a clip at `clip_beat` with
/// `notes_json` (the raw `notes[]` array text), at `bpm`, with the given
/// channel values, routed through a Master bus to the `out-main` port.
fn write_midi_project(
    dir: &Path,
    bpm: f64,
    clip_beat: f64,
    notes_json: &str,
    gain: f64,
    pan: f64,
    mute: bool,
) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": {bpm} }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "sources": [],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Keys",
      "type": "midi",
      "channel": {{
        "gain": {{ "value": {gain} }},
        "pan": {{ "value": {pan} }},
        "mute": {{ "value": {mute} }},
        "output": {{ "bus": "bus-master" }}
      }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "beats": {clip_beat} }},
          "content": {{ "type": "midi", "notes": {notes_json} }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#
        ),
    )
    .unwrap();
}

/// Installs a plan's lines on the engine so deterministic windows can be
/// rendered without a wall-clock worker.
fn engine_with_lines(plan: PlaybackPlan) -> CarmaEngine {
    *plan.engine.playback.lock().unwrap() = plan.lines;
    plan.engine
}

/// Peak amplitude per channel of one rendered window at `position`.
fn render_peak(engine: &mut CarmaEngine, position: u64, frames: usize) -> (f32, f32) {
    let mut out = vec![0.0f32; frames * CHANNELS];
    engine.render_quantum(position, &mut out);
    let (mut l, mut r) = (0.0f32, 0.0f32);
    for [sl, sr] in out.as_chunks::<2>().0 {
        l = l.max(sl.abs());
        r = r.max(sr.abs());
    }
    (l, r)
}

#[test]
fn midi_clip_renders_tone_for_exactly_its_gate() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_gate_{}", std::process::id()));
    // 120 bpm → 24000-frame beats; note at beat 0 with a 0.5-beat gate
    // (12000 frames) → tone from frame 0 through 11999, silence from 12000.
    write_midi_project(
        &dir,
        120.0,
        0.0,
        r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":0.5}}]"#,
        1.0,
        0.0,
        false,
    );
    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 1, "one midi clip resolves to one line");
    let mut engine = engine_with_lines(plan);
    let tone = render_peak(&mut engine, 2048, 1024);
    assert!(
        tone.0 > 0.01 && tone.1 > 0.01,
        "the note must sound inside its gate"
    );
    let after = render_peak(&mut engine, 12_000, 1024);
    assert_eq!(after, (0.0, 0.0), "nothing may sound past the gate");
    let long_after = render_peak(&mut engine, 96_000, 1024);
    assert_eq!(long_after, (0.0, 0.0));
    std::fs::remove_dir_all(&dir).ok();
}

/// Writes a playback project with one midi track whose `channel.instrument`
/// references an instrument from an `instruments[]` registry built from
/// `instruments_json` (`None` leaves the track without a reference).
fn write_instrument_project(dir: &Path, instruments_json: &str, ref_id: Option<&str>) {
    std::fs::create_dir_all(dir).unwrap();
    let instruments_json = instruments_json.replace("{DIR}", &dir.display().to_string());
    let instrument = match ref_id {
        Some(id) => format!("\"instrument\": \"{id}\", "),
        None => String::new(),
    };
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120.0 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "instruments": {instruments_json},
  "tracks": [
    {{
      "id": "trk-1",
      "type": "midi",
      "channel": {{ {instrument}"output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "beats": 0.0 }},
          "content": {{ "type": "midi", "notes": [
            {{ "at": {{ "beats": 0.0 }}, "pitch": 60, "velocity": 100, "gate": {{ "beats": 0.5 }} }}
          ] }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
        ),
    )
    .unwrap();
}

#[test]
fn a_valid_reference_resolves_to_its_registry_entry_and_none_without_one() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_inst_res_{}", std::process::id()));
    let plugin_path = dir.join("plugins/ivory.clap");
    std::fs::create_dir_all(plugin_path.parent().unwrap()).unwrap();
    std::fs::write(&plugin_path, b"").unwrap();
    write_instrument_project(
        &dir,
        r#"[ { "id": "ivory", "format": "clap", "path": "{DIR}/plugins/ivory.clap" } ]"#,
        Some("ivory"),
    );
    let cfg = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let tracks = cfg.tracks();
    let track = tracks
        .iter()
        .find(|t| t.id.as_deref() == Some("trk-1"))
        .unwrap();
    let resolved = crate::midi::resolve_track_instrument(&cfg, track)
        .unwrap()
        .expect("a referenced instrument must resolve to its registry entry");
    assert_eq!(resolved.id.as_deref(), Some("ivory"));
    assert_eq!(resolved.format.as_deref(), Some("clap"));
    assert_eq!(
        resolved.path.as_deref(),
        Some(plugin_path.to_string_lossy().as_ref())
    );
    std::fs::remove_dir_all(&dir).ok();

    // A track without a reference keeps the tone double default (None), even
    // when the document carries a registry; the entry is only validated once
    // a track actually references it.
    let dir2 = std::env::temp_dir().join(format!("carma_inst_noref_{}", std::process::id()));
    write_instrument_project(
        &dir2,
        r#"[ { "id": "ivory", "format": "clap", "path": "plugins/ivory.clap" } ]"#,
        None,
    );
    let cfg2 = config::FileConfig::open(&dir2.join("project.json")).unwrap();
    let tracks2 = cfg2.tracks();
    let track2 = tracks2
        .iter()
        .find(|t| t.id.as_deref() == Some("trk-1"))
        .unwrap();
    assert!(
        crate::midi::resolve_track_instrument(&cfg2, track2)
            .unwrap()
            .is_none(),
        "no reference means the tone double"
    );
    std::fs::remove_dir_all(&dir2).ok();
}

#[test]
fn a_referenced_instrument_plans_and_renders_like_the_tone_double() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_inst_ok_{}", std::process::id()));
    let plugin_path = dir.join("plugins/ivory.clap");
    std::fs::create_dir_all(plugin_path.parent().unwrap()).unwrap();
    std::fs::write(&plugin_path, b"").unwrap();
    write_instrument_project(
        &dir,
        r#"[ { "id": "ivory", "format": "clap", "path": "{DIR}/plugins/ivory.clap" } ]"#,
        Some("ivory"),
    );
    // A valid reference resolves and the line carries it, but this change
    // introduces no audio difference: the voice is still the tone double.
    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    assert_eq!(plan.lines.len(), 1, "one midi clip resolves to one line");
    let mut engine = engine_with_lines(plan);
    let tone = render_peak(&mut engine, 2048, 1024);
    assert!(
        tone.0 > 0.01 && tone.1 > 0.01,
        "a referenced instrument must still sound the tone double's gate"
    );
    let after = render_peak(&mut engine, 12_000, 1024);
    assert_eq!(after, (0.0, 0.0), "nothing may sound past the gate");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_unknown_instrument_reference_fails_the_plan_before_start() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_inst_miss_{}", std::process::id()));
    write_instrument_project(
        &dir,
        r#"[ { "id": "ivory", "format": "clap", "path": "plugins/ivory.clap" } ]"#,
        Some("piano"),
    );
    let err = match CarmaEngine::plan_playback(&dir.join("project.json"), true, None) {
        Ok(_) => panic!("a document referencing an unknown instrument must not plan"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("unknown instrument piano"),
        "got: {err:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_instrument_without_a_loadable_path_fails_the_plan_but_the_format_is_the_hosts() {
    ensure_catalog();
    // The engine checks the reference resolves and its path exists; the
    // format vocabulary is the host's (a `vst3` entry — or one without a
    // format at all — plans, and the host's session factory refuses what has
    // no backend). An entry with nothing to load fails before start.
    for (label, file, entry, expected) in [
        (
            "vst3",
            Some("ivory.vst3"),
            r#"[ { "id": "ivory", "format": "vst3", "path": "{DIR}/ivory.vst3" } ]"#,
            true,
        ),
        (
            "nofmt",
            Some("ivory.clap"),
            r#"[ { "id": "ivory", "path": "{DIR}/ivory.clap" } ]"#,
            true,
        ),
        (
            "nopath",
            None,
            r#"[ { "id": "ivory", "format": "clap" } ]"#,
            false,
        ),
    ] {
        let dir = std::env::temp_dir().join(format!("carma_inst_{}_{}", label, std::process::id()));
        if let Some(name) = file {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), b"").unwrap();
        }
        write_instrument_project(&dir, entry, Some("ivory"));
        if expected {
            assert!(
                CarmaEngine::plan_playback(&dir.join("project.json"), true, None).is_ok(),
                "[{label}] the engine must accept the format, the host owns it"
            );
        } else {
            let err = match CarmaEngine::plan_playback(&dir.join("project.json"), true, None) {
                Ok(_) => panic!("[{label}] an entry without a path must not plan"),
                Err(e) => e,
            };
            assert!(
                err.to_string().contains("no path"),
                "[{label}] expected 'no path', got: {err:?}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn the_newest_midi_clip_wins_on_top_and_the_older_stays_silent_underneath() {
    ensure_catalog();
    // Two overlapping takes on one midi track, apart from anything the take
    // bed does: an older clip (first in the array) with notes at beats 0, 2
    // and 6, and a newer take on top with one note at beat 1. The newer clip
    // covers beats [0, 1.5), so the older note at beat 0 is masked out while
    // the older notes at beats 2 and 6 keep sounding — nothing is deleted.
    let dir = std::env::temp_dir().join(format!("carma_midi_top_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "sources": [],
  "tracks": [
    {
      "id": "trk-1", "type": "midi",
      "channel": { "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "older", "position": { "beats": 0.0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } },
            { "at": { "beats": 2.0 }, "pitch": 62, "velocity": 100, "gate": { "beats": 0.5 } },
            { "at": { "beats": 6.0 }, "pitch": 64, "velocity": 100, "gate": { "beats": 0.5 } }
          ] } },
        { "id": "newer", "position": { "beats": 0.0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 1.0 }, "pitch": 72, "velocity": 110, "gate": { "beats": 0.5 } }
          ] } }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();

    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    // The track's audible notes merge into ONE line: a stateful instrument
    // is driven by a single window stream, so stacked takes (which the
    // extent mask already resolves) become one time-ordered note list, not
    // one interleaved stream per clip.
    assert_eq!(plan.lines.len(), 1, "the masked takes merge into one line");
    let mut engine = engine_with_lines(plan);

    // Beat 0 (frame 0): the older note is covered by the newer take's extent
    // [0, 1.5) and must not sound.
    let head = render_peak(&mut engine, 2048, 1024);
    assert_eq!(head, (0.0, 0.0), "the covered older note is silent");
    // Beat 1: the newer take's own note sounds.
    let top = render_peak(&mut engine, 24_000 + 2048, 1024);
    assert!(top.0 > 0.01, "the newer note must sound on top: {top:?}");
    // Beats 2 and 6: outside the newer extent, the older notes still play.
    let older_2 = render_peak(&mut engine, 2 * 24_000 + 2048, 1024);
    assert!(
        older_2.0 > 0.01,
        "the uncovered older note at beat 2 must play"
    );
    let older_6 = render_peak(&mut engine, 6 * 24_000 + 2048, 1024);
    assert!(
        older_6.0 > 0.01,
        "the uncovered older note at beat 6 must play"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn midi_velocity_gain_mute_and_pan_scale_the_tone() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_scales_{}", std::process::id()));
    let vel100 = r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":1.0}}]"#;
    let vel50 = r#"[{"at":{"beats":0.0},"pitch":60,"velocity":50,"gate":{"beats":1.0}}]"#;

    write_midi_project(&dir, 120.0, 0.0, vel100, 1.0, 0.0, false);
    let loud = render_peak(
        &mut engine_with_lines(
            CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap(),
        ),
        2048,
        1024,
    );
    write_midi_project(&dir, 120.0, 0.0, vel50, 1.0, 0.0, false);
    let quiet = render_peak(
        &mut engine_with_lines(
            CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap(),
        ),
        2048,
        1024,
    );
    write_midi_project(&dir, 120.0, 0.0, vel100, 0.5, 0.0, false);
    let half = render_peak(
        &mut engine_with_lines(
            CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap(),
        ),
        2048,
        1024,
    );
    write_midi_project(&dir, 120.0, 0.0, vel100, 1.0, 0.0, true);
    let muted = render_peak(
        &mut engine_with_lines(
            CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap(),
        ),
        2048,
        1024,
    );
    write_midi_project(&dir, 120.0, 0.0, vel100, 1.0, 1.0, false);
    let hard_right = render_peak(
        &mut engine_with_lines(
            CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap(),
        ),
        2048,
        1024,
    );

    assert!(
        (loud.0 / quiet.0 - 4.0).abs() < 0.3,
        "velocity is squared: {:.3}",
        loud.0 / quiet.0
    );
    assert!(
        (loud.0 / half.0 - 2.0).abs() < 0.3,
        "track gain halves the tone: {:.3}",
        loud.0 / half.0
    );
    assert_eq!(muted, (0.0, 0.0), "a muted track renders silence");
    assert_eq!(hard_right.0, 0.0, "pan +1 must silence the left channel");
    assert!(hard_right.1 > 0.01);
    assert!(
        (hard_right.1 / loud.1 - 1.0).abs() < 0.1,
        "hard pan keeps the far channel at full level (a fade pan law): {:.3}",
        hard_right.1 / loud.1
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tempo_change_relocates_midi_notes_with_the_grid() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_tempo_{}", std::process::id()));
    // 480 bpm → 6000-frame beats; the note sits at beat 2 = frame 12000.
    write_midi_project(
        &dir,
        480.0,
        2.0,
        r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":0.5}}]"#,
        1.0,
        0.0,
        false,
    );
    let path = dir.join("project.json");
    let plan = CarmaEngine::plan_playback(&path, true, None).unwrap();
    let mut engine = engine_with_lines(plan);
    let old_frame = render_peak(&mut engine, 12_000, 512);
    assert!(old_frame.0 > 0.01, "the note sounds at beat 2 of 480 bpm");
    let early = render_peak(&mut engine, 6_000, 512);
    assert_eq!(early, (0.0, 0.0), "nothing sounds at beat 1 yet");

    // Live tempo change to 960 bpm (3000-frame beats): the note relocates to
    // beat 2 = frame 6000 through the re-plan at the next quantum boundary.
    config::set_value(&path, "tempo[0].bpm", "960").unwrap();
    engine.replan_session().unwrap();
    let new_frame = render_peak(&mut engine, 6_000, 512);
    assert!(new_frame.0 > 0.01, "the note relocated to the new grid");
    let old = render_peak(&mut engine, 12_000, 512);
    assert_eq!(old, (0.0, 0.0), "the old frame is silent after the re-grid");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn malformed_midi_clips_are_dropped_not_plan_errors() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_malformed_{}", std::process::id()));
    // Every note is malformed (pitch > 127, zero gate, missing gate): the
    // reader drops them all, the clip stays, playback renders silence.
    write_midi_project(
        &dir,
        120.0,
        0.0,
        r#"[{"at":{"beats":0.0},"pitch":200,"velocity":100,"gate":{"beats":0.5}},
            {"at":{"beats":1.0},"pitch":60,"velocity":100,"gate":{"beats":0.0}},
            {"at":{"beats":2.0},"pitch":60,"velocity":100}]"#,
        1.0,
        0.0,
        false,
    );
    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = engine_with_lines(plan);
    let window = render_peak(&mut engine, 0, 2048);
    assert_eq!(
        window,
        (0.0, 0.0),
        "dropped notes render silence, not noise"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn midi_and_audio_clips_must_share_one_output_port() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_route_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [
    { "alias": "out-a" },
    { "alias": "out-b" }
  ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    { "id": "trk-a", "channel": { "output": { "bus": "bus-a" } }, "clips": [
      { "id": "c-a", "position": { "audio": 0 }, "length": { "audio": 564480000 },
        "content": { "type": "audio", "source": "src-1", "offset": 0 } }
    ] },
    { "id": "trk-m", "type": "midi", "channel": { "output": { "bus": "bus-m" } }, "clips": [
      { "id": "c-m", "position": { "beats": 0.0 },
        "content": { "type": "midi", "notes": [
          { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } }
        ] } }
    ] }
  ],
  "buses": [
    { "id": "bus-a", "channel": { "output": { "port": "out-a" } } },
    { "id": "bus-m", "channel": { "output": { "port": "out-b" } } }
  ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_playback(&dir.join("project.json"), true, None) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("a multi-port route must fail the plan"),
    };
    assert!(
        err.contains("multiple output ports"),
        "must name the route conflict: {err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn midi_notes_wrap_inside_a_looping_section() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_midi_loop_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // 120 bpm → 24 000-frame beats; a 4-beat forever loop section [0, 96 000).
    // A clip of 4.75 beats crossing the seam holds one note at beat 4.25
    // (frame 102 000, past the section's end): the note wraps to the section
    // head and sounds for its whole half-beat gate there — at the wrapped
    // onset and its body — and nowhere else in the section.
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "tracks": [
    {
      "id": "trk-1",
      "name": "Keys",
      "type": "midi",
      "channel": {
        "gain": { "value": 1.0 },
        "mute": { "value": false },
        "output": { "bus": "bus-master" }
      },
      "clips": [
        {
          "id": "clip-1",
          "position": { "beats": 0.0 },
          "length": { "beats": 4.75 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 4.25 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } }
          ] }
        }
      ]
    }
  ],
  "playback": { "start": { "audio": 0 }, "loops": [
    { "id": "loop-1", "start": { "audio": 0 }, "end": { "audio": 564480000 },
      "repeat_count": "forever", "enabled": true }
  ] },
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();
    let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true, None).unwrap();
    let mut engine = engine_with_lines(plan);
    engine.set_loop_sections(vec![playback::LoopSection {
        start: 0,
        end: 96_000,
        passes: None,
    }]);

    // At the section head the seam's overhang is the note's tail; its wrapped
    // onset starts at frame 6 000, so positions before it are silent.
    let before = render_peak(&mut engine, 1_000, 1_024);
    assert_eq!(
        before,
        (0.0, 0.0),
        "nothing at the head before the wrapped note"
    );
    // The note wraps to [6 000, 18 000): audible at its wrapped onset and
    // body, exactly as a note that started in the section would be.
    let onset = render_peak(&mut engine, 6_000, 1_024);
    assert!(onset.0 > 0.01, "the wrapped onset must sound in the loop");
    let body = render_peak(&mut engine, 12_000, 1_024);
    assert!(
        body.0 > 0.01,
        "the wrapped note must keep sounding past its onset"
    );
    // Past its folded gate the loop is silent again until the next lap.
    let after = render_peak(&mut engine, 19_000, 1_024);
    assert_eq!(after, (0.0, 0.0), "the wrapped note has left its gate");
    std::fs::remove_dir_all(&dir).ok();
}

// --- Notes-only take (midi input surface) ---

/// Writes a project with two midi tracks — the take target `trk-t` (its clip
/// at beat 4 must be muted in the take bed) and a second track `trk-o` (whose
/// clip at beat 0 must still play) — plus the optional metronome block.
fn write_midi_take_project(dir: &Path, count_off_bars: u64) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars},
    "first_beat": {{ "frequency_hz": 880, "gain": 0.8 }},
    "other_beats": {{ "frequency_hz": 440, "gain": 0.6 }} }},
  "sources": [],
  "tracks": [
    {{
      "id": "trk-t",
      "type": "midi",
      "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }},
                    "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-t",
          "position": {{ "beats": 4.0 }},
          "content": {{ "type": "midi", "notes": [
            {{ "at": {{ "beats": 0.0 }}, "pitch": 55, "velocity": 100, "gate": {{ "beats": 0.5 }} }}
          ] }}
        }}
      ]
    }},
    {{
      "id": "trk-o",
      "type": "midi",
      "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }},
                    "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-o",
          "position": {{ "beats": 0.0 }},
          "content": {{ "type": "midi", "notes": [
            {{ "at": {{ "beats": 0.0 }}, "pitch": 72, "velocity": 100, "gate": {{ "beats": 0.5 }} }}
          ] }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#
        ),
    )
    .unwrap();
}

#[test]
fn plan_midi_take_fails_fast_when_the_target_is_unknown_or_not_midi() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mt_unknown_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let file = dir.join("project.json");

    let err = match CarmaEngine::plan_midi_take(&file, "trk-nope", true, None) {
        Ok(_) => panic!("an unknown track must not plan"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("no midi track with id trk-nope"),
        "{err}"
    );

    // An audio track is refused before start, like any non-midi target.
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": { "outputs": [ { "alias": "out-1" } ] },
  "tracks": [ { "id": "trk-a", "clips": [] } ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_midi_take(&file, "trk-a", true, None) {
        Ok(_) => panic!("an audio track must not plan a notes take"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("is not a midi track"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_midi_take_target_with_an_unknown_instrument_fails_before_start() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mt_inst_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": { "outputs": [ { "alias": "out-1" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "instruments": [ { "id": "ivory", "format": "clap", "path": "pivory.clap" } ],
  "tracks": [
    { "id": "trk-m", "type": "midi",
      "channel": { "instrument": "piano", "output": { "bus": "bus-1" } }, "clips": [] }
  ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_midi_take(&dir.join("project.json"), "trk-m", true, None) {
        Ok(_) => panic!("a take onto a track referencing an unknown instrument must not plan"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("unknown instrument piano"),
        "got: {err:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn notes_take_bed_mutes_the_target_keeps_others_and_sounds_pushed_notes() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mt_bed_{}", std::process::id()));
    // Metronome off (no pre-roll): clip musical positions are session frames.
    write_midi_take_project(&dir, 0);
    // The fixture enables the metronome; flip it off for the flat grid.
    let file = dir.join("project.json");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("\"enabled\": true", "\"enabled\": false"),
    )
    .unwrap();

    let plan = CarmaEngine::plan_midi_take(&file, "trk-t", true, None).unwrap();
    assert_eq!(plan.track_id, "trk-t");
    let mut engine = plan.engine;
    assert_eq!(engine.midi_take_target(), Some("trk-t".into()));
    assert!(
        engine.playback_line_count() >= 2,
        "the bed keeps the other midi track and the pushed-notes line"
    );

    // The other track's clip (beat 0) still plays its tone at the head.
    let other = render_peak(&mut engine, 0, 1_024);
    assert!(
        other.0 > 0.01,
        "the other track's clip must play: {other:?}"
    );
    // The target track's own clip (beat 4) is muted in the take bed.
    let target = render_peak(&mut engine, 4 * 24_000, 1_024);
    assert_eq!(target, (0.0, 0.0), "the target's own clips must be muted");

    // A pushed note lands frame-stamped and sounds through the instrument
    // line exactly within its gate: on at frame 100 000, off 130 000 later.
    engine.midi_take_note_on(100_000, 60, 100);
    let gate = engine.midi_take_note_off(130_000, 60).unwrap();
    assert_eq!(gate, 30_000, "gate = off − on");
    assert_eq!(engine.midi_pushed_note_count(), 1);
    let before = render_peak(&mut engine, 90_000, 1_024);
    assert_eq!(before, (0.0, 0.0), "nothing before the pushed onset");
    let onset = render_peak(&mut engine, 100_000, 1_024);
    assert!(onset.0 > 0.01, "the pushed note must sound at its onset");
    let body = render_peak(&mut engine, 125_000, 1_024);
    assert!(body.0 > 0.01, "the pushed note must sound through its gate");
    let after = render_peak(&mut engine, 130_000, 1_024);
    assert_eq!(after, (0.0, 0.0), "the pushed note stops at its gate");

    // A **held** note (its off never arrived) must sound on the monitor
    // while the take runs: the live line renders pending notes as sounding
    // from their onset, so playing the vkey is audible during the take and
    // not only after the gate closes.
    engine.midi_take_note_on(200_000, 62, 90);
    let held = render_peak(&mut engine, 205_000, 1_024);
    assert!(
        held.0 > 0.01,
        "a held pushed note must sound before its off: {held:?}"
    );
    // The held tone must be continuous across window edges: an open note's
    // gate is a fixed sentinel, so the instrument's envelope never re-draws
    // a release ramp at a window boundary (a growing gate squeezed and
    // re-released the tone every window, buzzing instead of sounding).
    let w = 1_024usize;
    let mut first = vec![0.0f32; w * CHANNELS];
    engine.render_quantum(204_000, &mut first);
    let mut second = vec![0.0f32; w * CHANNELS];
    engine.render_quantum(204_000 + w as u64, &mut second);
    let tail = first[first.len() - 16..].iter().map(|s| s.abs());
    let tail_mean = tail.sum::<f32>() / 16.0;
    assert!(
        tail_mean > 0.1,
        "the held tone must not fade at a window edge: {tail_mean}"
    );
    let boundary_jump = (first[first.len() - CHANNELS] - second[0]).abs();
    assert!(
        boundary_jump < 0.1,
        "the held tone must be seamless across the window edge: {boundary_jump}"
    );
    let gate2 = engine.midi_take_note_off(215_000, 62).unwrap();
    assert_eq!(gate2, 15_000, "gate = off − on");
    let after_off = render_peak(&mut engine, 215_000, 1_024);
    assert_eq!(
        after_off,
        (0.0, 0.0),
        "after the off the held note stops at its gate: {after_off:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_count_off_clicks_use_the_deeper_default_tone() {
    ensure_catalog();
    // The run-sheet fixture (metronome enabled, one bar of count-off, no
    // `count_off` sub-block): the click line a midi/audio take builds must
    // sound its count-in clicks at the deeper default, so the count-off is
    // distinguishable from the recorded cycle's downbeat.
    let dir = std::env::temp_dir().join(format!("carma_mt_click_{}", std::process::id()));
    write_midi_take_project(&dir, 1);
    let mut line = CarmaEngine::click_line_from_file(&dir.join("project.json")).unwrap();
    assert_eq!(line.count_off_beats(), 4, "one 4/4 bar of pre-roll clicks");

    // Zero crossings over the click's 50 ms tell the dominant pitch: 220 Hz
    // crosses ~22 times, the 880 Hz downbeat ~88.
    use interfaces::{PlaybackSource as _, CHANNELS};
    let crossings = |line: &mut ClickLine, at: u64| -> u64 {
        let mut out = vec![0.0f32; 2_400 * CHANNELS];
        line.render(at, &mut out);
        let mut flips = 0u64;
        let mut last = 0i8;
        for s in out.iter().step_by(CHANNELS) {
            if s.abs() > 1e-3 {
                let sign = if *s > 0.0 { 1 } else { -1 };
                if last != 0 && sign != last {
                    flips += 1;
                }
                last = sign;
            }
        }
        flips
    };
    let octave_ratio = crossings(&mut line, 4 * 24_000);
    let count_off = crossings(&mut line, 0);
    assert!(
        count_off * 4 <= octave_ratio + 40,
        "count-off crossings {count_off} should be about a quarter of the downbeat's {octave_ratio}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn notes_inside_the_pre_roll_are_dropped_and_merge_resolves_session_beats() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mt_pre_{}", std::process::id()));
    // 2 bars of 4/4 at 120 bpm: an 8-beat (192 000-frame) pre-roll, so the
    // take starts at session beat 8 and frames 8.0/8.5/10.0 merge at offsets
    // 0.0/0.5/2.0 (the ticket's example).
    write_midi_take_project(&dir, 2);
    let file = dir.join("project.json");
    let plan = CarmaEngine::plan_midi_take(&file, "trk-t", true, None).unwrap();
    let mut engine = plan.engine;
    assert_eq!(engine.recording_offset(), 8 * 24_000);

    // The click still plays in the take bed across the pre-roll (and the
    // rendered-notes line adds nothing yet).
    let click = render_peak(&mut engine, 0, 1_024);
    assert!(
        click.0 > 0.01,
        "the metronome click must sound in the notes take bed: {click:?}"
    );

    // A note inside the pre-roll is dropped: its off has no pending on to
    // close, so it never enters the episode.
    engine.midi_take_note_on(50_000, 60, 100);
    assert_eq!(
        engine.midi_take_note_off(60_000, 60),
        None,
        "a pre-roll on is dropped, so its off closes nothing"
    );
    assert_eq!(engine.midi_pushed_note_count(), 0);

    // Notes after capture start: on/off pairs landing on 8.0, 8.5 and 10.0.
    engine.midi_take_note_on(192_000, 60, 100);
    let g1 = engine.midi_take_note_off(204_000, 60).unwrap();
    engine.midi_take_note_on(204_000, 64, 90);
    let g2 = engine.midi_take_note_off(210_000, 64).unwrap();
    engine.midi_take_note_on(240_000, 67, 80);
    let g3 = engine.midi_take_note_off(264_000, 67).unwrap();
    assert_eq!((g1, g2, g3), (12_000, 6_000, 24_000));
    assert_eq!(engine.midi_pushed_note_count(), 3);

    // The session stops with the clock at frame 264 000 (session beat 11).
    engine.clock.lock().unwrap().advance(264_000);
    let merge = engine.midi_take_merge().unwrap().unwrap();
    assert_eq!(merge.track_id, "trk-t");
    assert_eq!(
        merge.start_beats, 0.0,
        "the take anchors at the project start, not the count-off end"
    );
    assert_eq!(
        merge.notes,
        vec![
            config::MidiTakeNote {
                at_beats: 0.0,
                pitch: 60,
                velocity: 100,
                gate_beats: 0.5
            },
            config::MidiTakeNote {
                at_beats: 0.5,
                pitch: 64,
                velocity: 90,
                gate_beats: 0.25
            },
            config::MidiTakeNote {
                at_beats: 2.0,
                pitch: 67,
                velocity: 80,
                gate_beats: 1.0
            },
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_notes_take_writes_no_wav_and_drops_the_missing_pending_pair() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mt_nowav_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    std::fs::write(
        dir.join("project.json"),
        text.replace("\"enabled\": true", "\"enabled\": false"),
    )
    .unwrap();
    let plan = CarmaEngine::plan_midi_take(&dir.join("project.json"), "trk-t", true, None).unwrap();
    let mut engine = plan.engine;
    engine.start_midi_take().unwrap();
    // Let the worker advance the clock a little, then stop cleanly.
    std::thread::sleep(std::time::Duration::from_millis(40));
    engine.stop().unwrap();
    assert_eq!(engine.status().written_frames, 0, "no frames are written");
    assert!(
        !dir.join("media").exists() || std::fs::read_dir(dir.join("media")).unwrap().count() == 0,
        "a notes-only take must leave no media/ take file"
    );

    // A stray off with no pending on is reported as gate zero, nothing closes.
    let plan = CarmaEngine::plan_midi_take(&dir.join("project.json"), "trk-t", true, None).unwrap();
    let engine = plan.engine;
    assert_eq!(engine.midi_take_note_off(24_000, 60), None);
    assert_eq!(engine.midi_pushed_note_count(), 0);
    std::fs::remove_dir_all(&dir).ok();
}

// --- Record into an audio track (take authoring) ---

/// Writes a project with two audio tracks — the take target `trk-t` (its clip
/// at frame 96 000 must be muted in its take bed) and a second track `trk-o`
/// (whose clip at frame 0 must still play) — both on one shared tone source,
/// plus the input port surface a take needs. The metronome block is optional
/// and off by default (`enabled` false), so the bed renders at document
/// positions (no count-off delay).
fn write_audio_take_project(dir: &Path, count_off_bars: u64) {
    std::fs::create_dir_all(dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 6 * 24_000, 0.5);
    // The metronome is off for a zero-bar pre-roll (the bed renders at
    // document positions); a pre-rolled take enables it.
    let metronome_enabled = if count_off_bars == 0 { "false" } else { "true" };
    let bed_frames = 6 * 24_000;
    let src_frames = serde_json::json!(bed_frames).to_string();
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": {metronome_enabled}, "count_off_bars": {count_off_bars},
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "out-main"}} }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav", "frames": {src_frames} }} ],
  "tracks": [
    {{
      "id": "trk-t",
      "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }},
                    "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-t",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }},
    {{
      "id": "trk-o",
      "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }},
                    "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-o",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
            ticks(96_000),
            ticks(6 * 24_000),
            ticks(48_000),
        ),
    )
    .unwrap();
}

#[test]
fn plan_record_into_track_fails_fast_when_the_target_is_unknown_or_midi() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_at_unknown_{}", std::process::id()));
    write_audio_take_project(&dir, 0);
    let file = dir.join("project.json");

    let err = match CarmaEngine::plan_record_into_track(&file, None, "trk-nope", true) {
        Ok(_) => panic!("an unknown target must not plan"),
        Err(e) => e,
    };
    assert!(
        err.to_string().contains("no audio track with id trk-nope"),
        "{err}"
    );

    // A midi track is refused before start: the notes-only take owns midi
    // targets. The plain take (no target) still plans on the same document.
    std::fs::write(
        &file,
        r#"{
  "ports": { "inputs": [ { "alias": "in-1" } ],
             "outputs": [ { "alias": "out-1" } ] },
  "tracks": [ { "id": "trk-m", "type": "midi", "clips": [] } ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_record_into_track(&file, None, "trk-m", true) {
        Ok(_) => panic!("a midi target must not plan an audio take"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("is not an audio track"), "{err}");
    assert!(
        CarmaEngine::plan_record(&file, None, None, true).is_ok(),
        "the plain take must still plan on the same document"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_into_audio_track_mutes_the_target_track_keeps_others_and_replans() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_at_bed_{}", std::process::id()));
    write_audio_take_project(&dir, 0); // metronome off: no count-off delay

    let plan = CarmaEngine::plan_record_into_track(&dir.join("project.json"), None, "trk-t", true)
        .unwrap();
    assert_eq!(plan.engine.audio_take_target(), Some("trk-t".into()));
    let mut engine = plan.engine;
    assert_eq!(
        engine.playback_line_count(),
        1,
        "the take bed keeps only the other track's clip"
    );

    // The other track's clip (frame 0) still plays its tone; the target
    // track's own clip (frame 96 000) is muted in the take bed.
    let other = render_peak(&mut engine, 0, 1_024);
    assert!(
        other.0 > 0.01,
        "the other track's clip must play: {other:?}"
    );
    let target = render_peak(&mut engine, 96_000, 1_024);
    assert_eq!(target, (0.0, 0.0), "the target's own clips must be muted");

    // A live re-plan (document `config` notify) rebuilds the same muted bed:
    // drop the other track's clip from the doc, re-plan, and the bed is empty.
    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    doc["tracks"][1]["clips"] = serde_json::json!([]);
    std::fs::write(
        dir.join("project.json"),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
    engine.replan_session().unwrap();
    assert_eq!(
        engine.playback_line_count(),
        0,
        "the re-plan still mutes the target and drops the removed track"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_into_audio_track_uses_the_count_off_end_as_the_take_pole() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_at_start_{}", std::process::id()));
    // 1 bar of 4/4 at 120 bpm: a 96 000-frame pre-roll. The engine reports
    // the count-off end as the take's recording offset.
    write_audio_take_project(&dir, 1);
    let file = dir.join("project.json");
    let plan = CarmaEngine::plan_record_into_track(&file, None, "trk-t", true).unwrap();
    assert_eq!(
        plan.engine.recording_offset(),
        96_000,
        "a 1-bar pre-roll at 120 bpm is 96 000 frames"
    );
    assert_eq!(plan.engine.audio_take_target(), Some("trk-t".into()));
    assert_eq!(
        plan.engine.playback_line_count(),
        2,
        "the bed is the click + the other track's clip"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- Stateful session semantics (instrument-host 02) ---

/// The compiled plugin library of a `test-clap-*` workspace crate, found by
/// scanning the whole `target/debug` tree for the newest `lib<name>.so` (cargo
/// rebuilds dev-dependency cdylibs into `build/<crate>/<hash>/out/`, while a
/// possibly stale copy sits at `debug/lib<name>.so`).
fn plugin_library(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    // Climb to the target root: the directory that directly contains `debug`.
    let mut debug = exe.parent().expect("exe directory").to_path_buf();
    while !debug.file_name().is_some_and(|n| n == "debug") {
        if !debug.pop() {
            panic!("no target/debug above {}", exe.display());
        }
    }
    let want = format!("lib{name}.so");
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    let mut stack = vec![debug];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == want.as_str()) {
                if let Ok(meta) = std::fs::metadata(&path) {
                    let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                    if best.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
                        best = Some((path, mtime));
                    }
                }
            }
        }
    }
    best.map(|(p, _)| p)
        .unwrap_or_else(|| panic!("{want} not found under target/debug"))
}

/// Spawns a real `carma synth` host for `config` (in-process over the bound
/// midi socket).
fn serve_host(config: &std::path::Path) -> std::thread::JoinHandle<()> {
    let config = config.to_path_buf();
    std::thread::spawn(move || {
        let socket = audio_io::midi_socket_path(&config).expect("midi socket path");
        let conn = std::os::unix::net::UnixStream::connect(&socket).expect("host connects");
        let _ = synth::serve_stream(conn, &config);
    })
}

/// Writes a playback project with one midi track holding a one-note clip at
/// beat 0 (gate 1 beat = 24000 frames) referenced to the registry instrument
/// `id` (at `plugin_path`), and an optional `playback.loops` region from
/// frame 0 to `loop_end_frames` with `loop_count` (`None` = no loops).
fn write_session_project(
    dir: &Path,
    plugin_path: &Path,
    id: &str,
    plugin: Option<&str>,
    loop_end_frames: Option<u64>,
    loop_count: &str,
) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    // The registry entry names the descriptor inside the (merged) library.
    let plugin = plugin
        .map(|p| format!(", \"plugin\": \"{p}\""))
        .unwrap_or_default();
    let loops = match loop_end_frames {
        Some(end) => format!(
            r#""playback": {{ "start": {{ "audio": 0 }}, "loops": [ {{ "start": {{ "audio": 0 }}, "end": {{ "audio": {} }}, "repeat_count": "{loop_count}", "enabled": true }} ] }},"#,
            ticks(end)
        ),
        None => String::new(),
    };
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "instruments": [ {{ "id": "{id}", "format": "clap", "path": "{}"{plugin} }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "type": "midi",
      "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }}, "mute": {{ "value": false }},
                   "instrument": "{id}", "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "beats": 0 }},
          "content": {{ "type": "midi", "notes": [
            {{ "at": {{ "beats": 0 }}, "pitch": 60, "velocity": 100, "gate": {{ "beats": 1.0 }} }}
          ] }}
        }}
      ]
    }}
  ],
  {loops}
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
            plugin_path.display()
        ),
    )
    .unwrap();
    dir.join("project.json")
}

/// The counter instrument's expected peak for one fed note (count 1 of 10 at
/// velocity 100).
fn count_one_peak() -> f32 {
    0.1 * 100.0 / 127.0
}

/// Renders a window at `position`, retrying until the transport has answered
/// (the `carma synth` host connects asynchronously to the bound midi socket),
/// then returns the window's per-channel peaks.
fn render_until_audible(engine: &mut CarmaEngine, position: u64, frames: usize) -> (f32, f32) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let p = render_peak(engine, position, frames);
        if p.0 > 0.05 {
            return p;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer a window in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_loop_lap_replays_the_content_through_the_session_without_resetting_state() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_lap_{}", std::process::id()));
    let plugin = dir.join("counter.clap");
    let path = write_session_project(
        &dir,
        &plugin,
        "cnt",
        Some("dev.carma.test-clap-counter"),
        Some(48000),
        "forever",
    );
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let link = audio_io::MidiLink::bind(&path).expect("bind the midi socket");
    let host = serve_host(&path);
    let plan = CarmaEngine::plan_playback(&path, true, Some(link)).unwrap();
    let mut engine = engine_with_lines(plan);

    // Lap 1: the note fires, the counter reaches 1 (retrying until the host
    // has attached to the midi socket).
    let lap1 = render_until_audible(&mut engine, 0, 48_000);
    assert!(
        (lap1.0 - count_one_peak()).abs() < 0.01,
        "lap 1 must sound at the count-1 level, got {:.4}",
        lap1.0
    );

    // Lap 2 begins one lap later (walk frame 48000 folds to the section head);
    // the note replays through the same session — memory kept, so the count
    // grows to 2 instead of reissuing from a fresh instance.
    let lap2 = render_peak(&mut engine, 48_000, 48_000);
    assert!(
        (lap2.0 - 2.0 * count_one_peak()).abs() < 0.02,
        "lap 2 must replay at the count-2 level, got {:.4}",
        lap2.0
    );

    drop(engine);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_move_restart_via_the_transport_reloads_the_session_from_the_target() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_mv_{}", std::process::id()));
    let plugin = dir.join("counter.clap");
    let path = write_session_project(
        &dir,
        &plugin,
        "cnt",
        Some("dev.carma.test-clap-counter"),
        None,
        "forever",
    );
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let link = audio_io::MidiLink::bind(&path).expect("bind the midi socket");
    let host = serve_host(&path);
    let plan = CarmaEngine::plan_playback(&path, true, Some(link.clone())).unwrap();
    let mut engine = engine_with_lines(plan);

    // Two fed windows: the session kept its memory, count 2.
    let first = render_until_audible(&mut engine, 0, 48_000);
    assert!((first.0 - count_one_peak()).abs() < 0.01, "{:.4}", first.0);
    let second = render_peak(&mut engine, 0, 48_000);
    assert!(
        (second.0 - 2.0 * count_one_peak()).abs() < 0.02,
        "kept session counts 2, got {:.4}",
        second.0
    );

    // The engine arms a transport restart exactly like a `move` (the link's
    // restart flag is what jump_playback sets): the next window reloads the
    // instrument fresh from the target and the count restarts at 1.
    link.restart_sessions();
    let restarted = render_peak(&mut engine, 0, 48_000);
    assert!(
        (restarted.0 - count_one_peak()).abs() < 0.01,
        "a moved pass must restart at count 1, got {:.4}",
        restarted.0
    );

    drop(engine);
    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_line_rings_for_the_reported_tail_and_then_goes_silent() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_tr_{}", std::process::id()));
    let plugin = dir.join("tail.clap");
    let path = write_session_project(
        &dir,
        &plugin,
        "echo",
        Some("dev.carma.test-clap-tail"),
        None,
        "forever",
    );
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let link = audio_io::MidiLink::bind(&path).expect("bind the midi socket");
    let host = serve_host(&path);
    let plan = CarmaEngine::plan_playback(&path, true, Some(link.clone())).unwrap();
    let mut engine = engine_with_lines(plan);

    // The clip's content runs to frame 24000 (the note's gate end); with the
    // 1 s echo delay the ring reaches 72000. The line renders the ring past
    // its last note, then silence — a take or stop would have cut here
    // instead. A plugin's clock is its feed, so the test feeds one
    // continuous 1024-frame window stream from 0 (the way real playback
    // does): the note-off lands in its window, the echo rings past the
    // content end, and the final window is silence.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let p = render_peak(&mut engine, 0, 1024);
        if p.0 > 0.05 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer the tail instrument in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Restart the session (a move's signal) so the waiting loop's feeds do
    // not offset the instrument's frame clock, then play the clip linearly.
    link.restart_sessions();
    for pos in (0u64..73_728).step_by(1024) {
        let p = render_peak(&mut engine, pos, 1024);
        if pos == 24_576 {
            assert_eq!(
                p,
                (0.0, 0.0),
                "the 1 s delay leaves a silent gap right past the clip's end, got {:.4}",
                p.0
            );
        }
        if pos == 48_128 {
            assert!(p.0 > 0.0, "the 1 s echo must ring at 48128, got {:.4}", p.0);
        }
        if pos == 72_704 {
            assert_eq!(p, (0.0, 0.0), "once the tail is spent the line is silent");
        }
    }

    drop(engine);
    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_tone_double_renders_identical_bytes_under_moves_and_loop_folds() {
    ensure_catalog();
    // A fake session (no link, no host): the tone double is position-
    // addressable — a move that lands back on the same content, and a loop
    // lap folding its walk position back into the section, must reproduce the
    // exact same window bytes as the first render.
    let dir = std::env::temp_dir().join(format!("carma_bb_{}", std::process::id()));
    let path = dir.join("project.json");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &path,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "tracks": [
    { "id": "trk-1", "type": "midi",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-1", "position": { "beats": 0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } },
            { "at": { "beats": 2.0 }, "pitch": 64, "velocity": 90, "gate": { "beats": 0.5 } }
          ] } }
      ] }
  ],
  "playback": { "start": { "audio": 0 }, "loops": [ { "start": { "audio": 0 }, "end": { "audio": 282240000 }, "repeat_count": "forever", "enabled": true } ] },
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
    let plan = CarmaEngine::plan_playback(&path, true, None).unwrap();
    let mut engine = engine_with_lines(plan);

    // Same walk window rendered twice (a move that lands back on the spot).
    let mut a = vec![0.0f32; 1024 * CHANNELS];
    engine.render_quantum(2048, &mut a);
    let mut b = vec![0.0f32; 1024 * CHANNELS];
    engine.render_quantum(2048, &mut b);
    assert_eq!(a, b, "a re-rendered window must byte-match");

    // The same content at a loop lap: walk frame 50272 folds to 2048.
    let mut c = vec![0.0f32; 1024 * CHANNELS];
    engine.render_quantum(50_048, &mut c);
    assert_eq!(a, c, "a loop lap must byte-match the folded content");
    std::fs::remove_dir_all(&dir).ok();
}

/// A constant-tone playback line for the pause-fade test (a sine would alias
/// the fade measurement).
struct LoudLine;

impl PlaybackSource for LoudLine {
    fn render(&mut self, _position: u64, out: &mut [f32]) {
        for sample in out {
            *sample = 0.5;
        }
    }
}

#[test]
fn pause_fades_the_sound_out_before_the_session_freezes() {
    ensure_catalog();
    let records = Arc::new(Mutex::new(Vec::new()));
    let mut engine = CarmaEngine::with_parts(
        Box::new(FakeAudioSource::new()),
        Box::new(RecordingSink::new(Arc::clone(&records))),
        Box::new(|_| unreachable!("no recording in a playback session")),
    );
    engine
        .run_playback(vec![Box::new(LoudLine) as Box<dyn PlaybackSource + Send>])
        .unwrap();
    engine.pause_playback();

    // The fade renders 2400 frames past the pause before freezing.
    let fade_frames = (0.05 * SAMPLE_RATE as f64) as u64;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut frames = engine.sink_frames_played();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(5));
        let now = engine.sink_frames_played();
        if now == frames {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the paused session must settle"
        );
        frames = now;
    }
    assert!(
        frames >= fade_frames && frames <= fade_frames + interfaces::QUANTUM as u64,
        "the fade must play about 2400 frames past the pause, got {frames}"
    );
    let played = records.lock().unwrap().clone();
    // The last rendered frames end at silence: the ramp lands on zero.
    let tail_peak = played
        .iter()
        .rev()
        .take(2 * CHANNELS)
        .fold(0.0f32, |a, s| a.max(s.abs()));
    assert!(
        tail_peak < 0.005,
        "the fade must end near zero, got {tail_peak}"
    );
    // The fade ramps down: the start of the last quantum is louder than the
    // very end.
    let n = played.len();
    let mid = &played[n - 2 * CHANNELS * 64..n - 2 * CHANNELS];
    let mid_peak = mid.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    assert!(
        mid_peak > tail_peak * 8.0,
        "the fade must ramp downward: {mid_peak} vs {tail_peak}"
    );

    // Frozen: nothing more reaches the sink, and resume continues.
    std::thread::sleep(std::time::Duration::from_millis(120));
    let frozen = engine.sink_frames_played();
    assert!(
        frozen <= frames + interfaces::QUANTUM as u64,
        "after the fade the session must be frozen (grew to {frozen})"
    );
    engine.resume_playback();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.sink_frames_played() <= frozen {
        assert!(
            std::time::Instant::now() < deadline,
            "resumed playback must keep rendering"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop_playback();
}

#[test]
fn fake_monitor_take_records_the_fake_speakers_rendered_stream() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_monitorcap_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in" }} ],
    "outputs": [
      {{ "alias": "out-spk" }},
      {{ "alias": "out-hp" }}
    ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 0.5 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-spk" }} }} }}
  ]
}}"#,
            ticks(0),
            ticks(48_000)
        ),
    )
    .unwrap();

    let project = dir.join("project.json");
    let path = dir.join("take.wav");
    let plan = CarmaEngine::plan_record(&project, Some("out-spk"), Some(&path), true)
        .unwrap_or_else(|e| panic!("monitor take must plan: {e}"));
    let mut engine = plan.engine;
    engine.start(&path).unwrap();
    let target = 6_000u64;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.status().written_frames < target {
        assert!(
            std::time::Instant::now() < deadline,
            "monitor take stalled at {} frames",
            engine.status().written_frames
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    engine.stop().unwrap();

    let wav = read_wav_samples(&path);
    assert!(!wav.is_empty(), "monitor take must record frames");
    let frames = wav.len() / CHANNELS;

    // Render the same known project's clip stream offline: the fake monitor
    // take must equal what the fake sink rendered.
    let config = config::FileConfig::open(&project).unwrap();
    let mut built = playback::build_lines(&config, &dir, None).unwrap();
    let mut expected = vec![0.0f32; frames * CHANNELS];
    let mut scratch = vec![0.0f32; frames * CHANNELS];
    crate::runtime::render_lines_window(&mut built.lines, &[], 0, &mut expected, &mut scratch);

    assert_eq!(wav.len(), expected.len());
    let tol = 2.0 / 8_388_607.0;
    for (i, (&got, &want)) in wav.iter().zip(expected.iter()).enumerate() {
        assert!(
            (got - want).abs() <= tol,
            "sample {i} differs from the fake sink stream: {got} vs {want}"
        );
    }
    assert!(
        expected.iter().any(|s| (s - 0.125).abs() < 1e-6),
        "the project clip must actually reach Fake Speakers"
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fake_monitor_take_keeps_capturing_after_a_live_route_swap_back() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_monitorreplan_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    let project = dir.join("project.json");
    let write_project = |out_port: &str| {
        std::fs::write(
            &project,
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in" }} ],
    "outputs": [
      {{ "alias": "out-spk" }},
      {{ "alias": "out-hp" }}
    ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 0.5 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "{out_port}" }} }} }}
  ]
}}"#,
                ticks(48_000)
            ),
        )
        .unwrap();
    };
    write_project("out-hp");
    let path = dir.join("take.wav");
    let plan = CarmaEngine::plan_record(&project, Some("out-spk"), Some(&path), true)
        .unwrap_or_else(|e| panic!("monitor take must plan: {e}"));
    let mut engine = plan.engine;
    engine.start(&path).unwrap();
    let wait_for = |engine: &CarmaEngine, target: u64| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames < target {
            assert!(
                std::time::Instant::now() < deadline,
                "monitor take stalled at {} frames",
                engine.status().written_frames
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait_for(&engine, 2_400);
    write_project("out-spk");
    engine.replan_session().unwrap();
    wait_for(&engine, 8_400);
    engine.stop().unwrap();

    let wav = read_wav_samples(&path);
    let frames = wav.len() / CHANNELS;
    let heard_after_swap = wav[4_000 * CHANNELS..]
        .iter()
        .any(|s| (s - 0.125).abs() < 1e-3);
    assert!(
        heard_after_swap,
        "swap back onto Fake Speakers must be captured again"
    );
    assert!(
        frames >= 8_400,
        "take wrote all frames across the replan: {frames}"
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(&dir);
}

// --- Portable device ports and bindings: alias plans against the catalog ---

fn parse_catalog(text: &str) -> config::PortCatalog {
    config::PortCatalog::parse(text).unwrap()
}

fn plan_err<T>(result: Result<T, EngineError>) -> String {
    match result {
        Ok(_) => panic!("planning must fail"),
        Err(e) => e.to_string(),
    }
}

fn write_alias_playback_project(dir: &Path) {
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [ { "alias": "in" } ],
    "outputs": [ { "alias": "out-main" }, { "alias": "stale" } ]
  },
  "metronome": { "enabled": false, "output": { "port": "out-main" } },
  "tempo": [ { "bpm": 120 } ],
  "meter": [ { "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();
}

#[test]
fn alias_plan_matches_device_key_and_ignores_display_description() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_alias_key_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_alias_playback_project(&dir);
    let catalog = parse_catalog(
        r#"{"inputs":{"in":{"device_key":"fake-input-2","device":"Totally Renamed Input","channels":[1,2]}},
            "outputs":{"out-main":{"device_key":"fake-headphones","device":"Totally Renamed Output","channels":[1,2]}}}"#,
    );
    let playback =
        CarmaEngine::plan_playback_with_catalog(&dir.join("project.json"), true, None, &catalog)
            .unwrap();
    assert_eq!(
        playback.engine.wired_output_port().as_deref(),
        Some("out-main")
    );

    let take = CarmaEngine::plan_record_with_catalog(
        &dir.join("project.json"),
        Some("in"),
        None,
        true,
        &catalog,
    )
    .unwrap();
    assert_eq!(take.input_port_name, "Fake Input 2");
    assert_eq!(take.engine.wired_output_port().as_deref(), Some("out-main"));

    CarmaEngine::plan_metronome_with_catalog(&dir.join("project.json"), None, true, &catalog)
        .unwrap();

    // Offline render never reads the catalog and ignores the unused stale alias.
    assert!(CarmaEngine::plan_offline(&dir.join("project.json")).is_ok());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn alias_plan_errors_name_alias_route_and_live_candidates() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_alias_err_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_alias_playback_project(&dir);
    let project = dir.join("project.json");

    // Missing catalog binding.
    let empty = parse_catalog(r#"{"inputs":{},"outputs":{}}"#);
    let err = plan_err(CarmaEngine::plan_playback_with_catalog(
        &project, true, None, &empty,
    ));
    assert!(
        err.contains("missing binding for output alias \"out-main\""),
        "{err}"
    );
    let err = plan_err(CarmaEngine::plan_metronome_with_catalog(
        &project, None, true, &empty,
    ));
    assert!(
        err.contains("metronome output port") && err.contains("out-main"),
        "{err}"
    );
    assert!(
        err.contains("fake-headphones") && err.contains("Fake Headphones"),
        "{err}"
    );
    assert!(err.contains("fake-speakers"), "{err}");

    // Stale key: the display description names a live device, but matching is
    // by key only and never falls back to the description.
    let stale = parse_catalog(
        r#"{"inputs":{},"outputs":{"out-main":{"device_key":"fake-missing","device":"Fake Headphones","channels":[1,2]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_playback_with_catalog(
        &project, true, None, &stale,
    ));
    assert!(err.contains("missing device key \"fake-missing\""), "{err}");
    assert!(
        err.contains("out-main") && err.contains("clip output port"),
        "{err}"
    );
    assert!(
        err.contains("fake-headphones") && err.contains("fake-speakers"),
        "{err}"
    );

    // Referenced channel subset absent from the live device.
    let bad_channel = parse_catalog(
        r#"{"inputs":{},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[3]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_playback_with_catalog(
        &project,
        true,
        None,
        &bad_channel,
    ));
    assert!(err.contains("unavailable channel 3"), "{err}");
    assert!(
        err.contains("out-main") && err.contains("Fake Headphones"),
        "{err}"
    );

    // Missing input alias binding and unknown -p alias both list live inputs.
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project, None, None, true, &empty,
    ));
    assert!(
        err.contains("missing binding for input alias \"in\""),
        "{err}"
    );
    assert!(
        err.contains("fake-input-1") && err.contains("fake-input-2"),
        "{err}"
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("ghost"),
        None,
        true,
        &empty,
    ));
    assert!(err.contains("unknown input alias \"ghost\""), "{err}");
    assert!(
        err.contains("fake-input-1") && err.contains("fake-input-2"),
        "{err}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

fn write_output_alias_take_project(dir: &Path, inputs: &[&str], outputs: &[&str]) {
    let inputs = inputs
        .iter()
        .map(|a| format!(r#"{{ "alias": "{a}" }}"#))
        .collect::<Vec<_>>()
        .join(", ");
    let outputs = outputs
        .iter()
        .map(|a| format!(r#"{{ "alias": "{a}" }}"#))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{ "inputs": [{inputs}], "outputs": [{outputs}] }}
}}"#
        ),
    )
    .unwrap();
}

#[test]
fn output_alias_monitor_resolution_uses_keys_and_errors_explicitly() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_outalias_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_output_alias_take_project(&dir, &["in", "in-mono"], &["out-spk", "out-hp"]);
    let project = dir.join("project.json");

    // Default first input alias resolves to the live hardware input.
    let default_catalog = parse_catalog(
        r#"{"inputs":{"in":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-mono":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{}}"#,
    );
    let take = CarmaEngine::plan_record_with_catalog(&project, None, None, true, &default_catalog)
        .unwrap();
    assert_eq!(take.input_port_name, "Fake Input 1");

    // A renamed output description still resolves by key, then reaches the
    // live monitor through `monitor_of`.
    let renamed = parse_catalog(
        r#"{"inputs":{},"outputs":{"out-spk":{"device_key":"fake-speakers","device":"Totally Renamed Sink","channels":[1,2]}}}"#,
    );
    let take =
        CarmaEngine::plan_record_with_catalog(&project, Some("out-spk"), None, true, &renamed)
            .unwrap();
    assert_eq!(take.input_port_name, "system: Fake Speakers (monitor)");

    // Missing output binding names the alias and live outputs.
    let empty = parse_catalog(r#"{"inputs":{},"outputs":{}}"#);
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("out-spk"),
        None,
        true,
        &empty,
    ));
    assert!(
        err.contains("missing binding for output alias \"out-spk\"")
            && err.contains("fake-speakers"),
        "{err}"
    );

    // Sink absent at use time names the output alias and live outputs.
    let missing_sink = parse_catalog(
        r#"{"inputs":{},"outputs":{"out-spk":{"device_key":"fake-missing","device":"Gone Speakers","channels":[1,2]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("out-spk"),
        None,
        true,
        &missing_sink,
    ));
    assert!(
        err.contains("output alias \"out-spk\"")
            && err.contains("fake-missing")
            && err.contains("fake-headphones")
            && err.contains("fake-speakers"),
        "{err}"
    );

    // Live sink without a monitor names the output alias and sink.
    let no_monitor = parse_catalog(
        r#"{"inputs":{},"outputs":{"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("out-hp"),
        None,
        true,
        &no_monitor,
    ));
    assert!(
        err.contains("output alias \"out-hp\"") && err.contains("fake-headphones"),
        "{err}"
    );

    // An alias on both sides, whether declared or only bound in the catalog,
    // is an ambiguity error.
    std::fs::write(
        &project,
        r#"{"ports":{"inputs":[{"alias":"x"}],"outputs":[{"alias":"x"}]}}"#,
    )
    .unwrap();
    let both = parse_catalog(
        r#"{"inputs":{"x":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{"x":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("x"),
        None,
        true,
        &both,
    ));
    assert!(err.contains("ambiguous") && err.contains("\"x\""), "{err}");
    write_output_alias_take_project(&dir, &["in"], &["out-spk"]);
    let bound_both = parse_catalog(
        r#"{"inputs":{"out-spk":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#,
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("out-spk"),
        None,
        true,
        &bound_both,
    ));
    assert!(
        err.contains("ambiguous") && err.contains("\"out-spk\""),
        "{err}"
    );

    // An input alias bound to a monitor key is not a hardware input.
    let monitor_binding = parse_catalog(
        r#"{"inputs":{"in":{"device_key":"fake-monitor","device":"system: Fake Speakers (monitor)","channels":[1,2]}},"outputs":{}}"#,
    );
    let err = plan_err(CarmaEngine::plan_record_with_catalog(
        &project,
        Some("in"),
        None,
        true,
        &monitor_binding,
    ));
    assert!(
        err.contains("\"in\"") && err.contains("fake-input-1") && err.contains("fake-input-2"),
        "{err}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

// --- Soundbank playback (Drum/Pad through the instrument seam) ---

/// Serializes tests that rewrite the shared global sound/soundbank catalogs
/// under the test data root.
fn library_lock() -> std::sync::MutexGuard<'static, ()> {
    use std::sync::{Mutex, OnceLock};
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Replaces the global sound and soundbank catalogs (and sound WAV files)
/// with the given JSON and fixtures.
fn write_library(sounds: &str, soundbanks: &str, wavs: &[(&str, usize, f32)]) {
    let root = config::library_root();
    let sounds_dir = config::sounds_dir();
    let banks_dir = root.join("soundbanks");
    let _ = std::fs::remove_dir_all(&sounds_dir);
    let _ = std::fs::remove_dir_all(&banks_dir);
    std::fs::create_dir_all(&sounds_dir).unwrap();
    std::fs::create_dir_all(&banks_dir).unwrap();
    for &(name, frames, value) in wavs {
        write_constant_wav(&sounds_dir.join(name), frames, value);
    }
    std::fs::write(sounds_dir.join("sounds.json"), sounds).unwrap();
    std::fs::write(banks_dir.join("soundbanks.json"), soundbanks).unwrap();
}

/// Writes a midi project with the given channel fragment (already comma
/// terminated if non-empty), instrument registry JSON and notes JSON.
fn write_voice_project(
    dir: &Path,
    channel_extra: &str,
    instruments_json: &str,
    notes_json: &str,
) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("project.json");
    std::fs::write(
        &path,
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }} ] }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120.0 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "instruments": {instruments_json},
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Source",
      "type": "midi",
      "channel": {{ {channel_extra}"output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "beats": 0.0 }},
          "content": {{ "type": "midi", "notes": {notes_json} }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#
        ),
    )
    .unwrap();
    path
}

/// Renders the same windows through the offline plan and the fake live plan.
fn render_offline_and_fake_live(
    project: &Path,
    windows: &[(u64, usize)],
) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let mut offline = CarmaEngine::plan_offline(project).unwrap();
    let mut offline_audio = Vec::new();
    for &(pos, frames) in windows {
        let mut out = vec![0.0f32; frames * CHANNELS];
        offline.render_window(pos, &mut out);
        offline_audio.push(out);
    }
    let plan = CarmaEngine::plan_playback(project, true, None).unwrap();
    let mut engine = engine_with_lines(plan);
    let mut live_audio = Vec::new();
    for &(pos, frames) in windows {
        let mut out = vec![0.0f32; frames * CHANNELS];
        engine.render_quantum(pos, &mut out);
        live_audio.push(out);
    }
    (offline_audio, live_audio)
}

fn first_window_peak_bytes(audio: &[Vec<f32>]) -> f32 {
    audio[0].iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

#[test]
fn drum_soundbank_plays_one_shot_byte_identically_live_and_offline() {
    ensure_catalog();
    let _lock = library_lock();
    let dir = std::env::temp_dir().join(format!("carma_drum_play_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // 1000-frame constant kick: sound gain 0.5, key gain 0.5 -> peak 0.1.
    write_library(
        r#"{"sounds":[{"id":"kick","name":"Kick","path":"kick.wav","gain":0.5,"note":36}]}"#,
        r#"{"soundbanks":[{"id":"kit-a","name":"Kit A","type":"drum","color":"blue",
            "keys":[{"key":36,"sound":"kick","gain":0.5,"plugins":[]}],"plugins":[]}]}"#,
        &[("kick.wav", 1000, 0.4)],
    );
    // Gate is only 0.01 beat = 240 frames: the 1000-frame sound must still
    // play one-shot past the note's gate and the clip's content end.
    let project = write_voice_project(
        &dir,
        r#""soundbank": "kit-a", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":100,"gate":{"beats":0.01}},
            {"at":{"beats":2.0},"pitch":60,"velocity":100,"gate":{"beats":0.01}}]"#,
    );
    let windows: Vec<(u64, usize)> = (0..=1200).step_by(200).map(|p| (p, 200)).collect();
    let (offline, live) = render_offline_and_fake_live(&project, &windows);
    assert_eq!(
        offline, live,
        "offline and fake live must be byte-identical"
    );
    let (offline_again, _) = render_offline_and_fake_live(&project, &windows);
    assert_eq!(offline, offline_again, "reruns must be byte-identical");

    let p0 = first_window_peak_bytes(&offline);
    assert!((p0 - 0.1).abs() < 0.01, "sound x key gain, got {p0}");
    // frame 800 is well past the 240-frame gate and still carries the sample.
    assert!(
        offline[4].iter().any(|s| s.abs() > 0.05),
        "one-shot sample must ring past its note gate"
    );
    // frame 1000+ is exactly silent.
    assert!(
        offline[5].iter().all(|s| *s == 0.0) && offline[6].iter().all(|s| *s == 0.0),
        "sample must end at its own length"
    );
    // Unassigned key 60 at beat 2 is silent, not an error.
    let (silent, _) = render_offline_and_fake_live(&project, &[(48_000, 256)]);
    assert!(
        silent[0].iter().all(|s| *s == 0.0),
        "an unassigned drum key must be silent"
    );

    // Velocity is ignored: the same key at velocity 1 has the same peak.
    let quiet_project = write_voice_project(
        &dir,
        r#""soundbank": "kit-a", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":1,"gate":{"beats":0.01}}]"#,
    );
    let (quiet, _) = render_offline_and_fake_live(&quiet_project, &[(0, 200)]);
    assert!(
        (first_window_peak_bytes(&quiet) - p0).abs() < 0.005,
        "velocity must not scale soundbank playback"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pad_soundbank_pitches_by_key_against_its_detected_or_default_note() {
    ensure_catalog();
    let _lock = library_lock();
    let dir = std::env::temp_dir().join(format!("carma_pad_play_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_library(
        r#"{"sounds":[
            {"id":"vox","name":"Vox","path":"vox.wav","gain":0.5,"note":48},
            {"id":"plain","name":"Plain","path":"plain.wav","gain":1.0}]}"#,
        r#"{"soundbanks":[
            {"id":"pad-detected","name":"Pad Detected","type":"pad","color":"blue",
             "keys":[{"key":48,"sound":"vox","gain":1.0,"plugins":[]},
                     {"key":60,"sound":"vox","gain":0.5,"plugins":[]},
                     {"key":72,"sound":"vox","gain":1.0,"plugins":[]}],
             "plugins":[]},
            {"id":"pad-default","name":"Pad Default","type":"pad","color":"blue",
             "keys":[{"key":60,"sound":"plain","gain":1.0,"plugins":[]},
                     {"key":67,"sound":"plain","gain":1.0,"plugins":[]},
                     {"key":72,"sound":"plain","gain":1.0,"plugins":[]}],
             "plugins":[]}]}"#,
        &[("vox.wav", 1000, 0.5), ("plain.wav", 1000, 0.5)],
    );
    let detected = write_voice_project(
        &dir,
        r#""soundbank": "pad-detected", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":48,"velocity":100,"gate":{"beats":0.01}},
            {"at":{"beats":1.0},"pitch":60,"velocity":100,"gate":{"beats":0.01}},
            {"at":{"beats":2.0},"pitch":72,"velocity":100,"gate":{"beats":0.01}}]"#,
    );
    let span = |pos: u64| -> (usize, f32) {
        let (audio, _) = render_offline_and_fake_live(&detected, &[(pos, 1024)]);
        let samples = &audio[0];
        let nonzero = samples
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|f| f[0] != 0.0)
            .count();
        (nonzero, samples.iter().fold(0.0f32, |a, s| a.max(s.abs())))
    };
    // key 48 with native note 48: 1000 frames at 0.5 * 0.5 * 1.0 = 0.25.
    let (n48, p48) = span(0);
    assert_eq!(n48, 1000, "native key plays the whole sound");
    assert!((p48 - 0.25).abs() < 0.01, "native amplitude {p48}");
    // key 60 against note 48 is +12 semitones: half length, assignment gain .5.
    let (n60, p60) = span(24_000);
    assert_eq!(n60, 500, "octave up halves the sample length");
    assert!(
        (p60 - 0.125).abs() < 0.01,
        "key gain scales amplitude {p60}"
    );
    // key 72 against note 48 is +24 semitones: quarter length.
    let (n72, _) = span(48_000);
    assert_eq!(n72, 250, "two octaves up quarters the length");

    let default_note = write_voice_project(
        &dir,
        r#""soundbank": "pad-default", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":0.01}},
            {"at":{"beats":1.0},"pitch":67,"velocity":100,"gate":{"beats":0.01}},
            {"at":{"beats":2.0},"pitch":72,"velocity":100,"gate":{"beats":0.01}}]"#,
    );
    let default_span = |pos: u64| -> usize {
        let (audio, _) = render_offline_and_fake_live(&default_note, &[(pos, 1024)]);
        audio[0]
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|f| f[0] != 0.0)
            .count()
    };
    assert_eq!(default_span(0), 1000, "missing note defaults to 60");
    let expected_67 = (1000.0f64 / 2f64.powf(7.0 / 12.0)).ceil() as usize;
    assert_eq!(
        default_span(24_000),
        expected_67,
        "7 semitones scales by ratio"
    );
    assert_eq!(default_span(48_000), 500, "octave against default note");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pad_clap_instrument_source_loads_and_renders() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_pad_clap_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugin = dir.join("plugins/tone.clap");
    std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let instruments = format!(
        r#"[{{"id":"tone","format":"clap","path":"{}"}}]"#,
        plugin.display()
    );
    let project = write_voice_project(
        &dir,
        r#""instrument": "tone", "#,
        &instruments,
        r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let mut offline = CarmaEngine::plan_offline(&project).unwrap();
    let mut out = vec![0.0f32; 1024 * CHANNELS];
    offline.render_window(0, &mut out);
    assert!(
        out.iter().fold(0.0f32, |a, s| a.max(s.abs())) > 0.01,
        "a pad source selecting a project CLAP instrument must load and sound"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn soundbank_and_instrument_selection_failures_name_the_entry() {
    ensure_catalog();
    let _lock = library_lock();
    let dir = std::env::temp_dir().join(format!("carma_sb_fail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_library(
        r#"{"sounds":[{"id":"kick","name":"Kick","path":"kick.wav","gain":1.0}]}"#,
        r#"{"soundbanks":[{"id":"kit-a","name":"Kit A","type":"drum","color":"gray",
            "keys":[{"key":36,"sound":"kick","gain":1.0,"plugins":[]}],"plugins":[]}]}"#,
        &[("kick.wav", 100, 0.5)],
    );

    // Unknown soundbank fails the plan naming the id.
    let unknown = write_voice_project(
        &dir.join("unknown"),
        r#""soundbank": "missing-bank", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let err = match CarmaEngine::plan_playback(&unknown, true, None) {
        Ok(_) => panic!("unknown soundbank must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("missing-bank") && err.to_lowercase().contains("soundbank"),
        "unknown soundbank error: {err}"
    );

    // channel.soundbank and channel.instrument are mutually exclusive.
    let both = write_voice_project(
        &dir.join("both"),
        r#""soundbank": "kit-a", "instrument": "tone", "#,
        r#"[{"id":"tone","format":"clap","path":"/tmp/tone.clap"}]"#,
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let err = match CarmaEngine::plan_playback(&both, true, None) {
        Ok(_) => panic!("both selections must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("kit-a") && err.contains("tone") && err.contains("channel"),
        "mutual exclusion error: {err}"
    );

    // A project instrument whose file is missing fails the plan naming the id.
    let missing_inst = write_voice_project(
        &dir.join("missing_inst"),
        r#""instrument": "tone", "#,
        r#"[{"id":"tone","format":"clap","path":"/definitely/missing/tone.clap"}]"#,
        r#"[{"at":{"beats":0.0},"pitch":60,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let err = match CarmaEngine::plan_playback(&missing_inst, true, None) {
        Ok(_) => panic!("missing instrument file must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("tone") && err.contains("/definitely/missing/tone.clap"),
        "missing instrument error: {err}"
    );

    // Missing sound asset fails naming bank, sound and path.
    std::fs::remove_file(config::sounds_dir().join("kick.wav")).unwrap();
    let missing_asset = write_voice_project(
        &dir.join("missing_asset"),
        r#""soundbank": "kit-a", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let err = match CarmaEngine::plan_offline(&missing_asset) {
        Ok(_) => panic!("missing sound asset must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("kit-a") && err.contains("kick") && err.contains("kick.wav"),
        "missing asset error must name bank/sound/path: {err}"
    );

    // Invalid WAV fails naming the path.
    std::fs::write(config::sounds_dir().join("kick.wav"), b"not a wav").unwrap();
    let err = match CarmaEngine::plan_playback(&missing_asset, true, None) {
        Ok(_) => panic!("invalid sound WAV must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("kick") && err.contains("kick.wav"),
        "invalid WAV error must name bank/sound/path: {err}"
    );

    // Malformed soundbank catalog fails naming the collection/entry.
    std::fs::write(
        config::library_root().join("soundbanks/soundbanks.json"),
        r#"{"soundbanks":[{"id":"broken","name":"Broken","type":"bogus","keys":[],"plugins":[]}]}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_offline(&missing_asset) {
        Ok(_) => panic!("malformed bank catalog must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("soundbanks") && err.contains("type"),
        "malformed catalog error: {err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn soundbank_edits_apply_at_the_next_reload_and_audio_tracks_stay_unread() {
    ensure_catalog();
    let _lock = library_lock();
    let dir = std::env::temp_dir().join(format!("carma_sb_reload_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_library(
        r#"{"sounds":[{"id":"kick","name":"Kick","path":"kick.wav","gain":1.0}]}"#,
        r#"{"soundbanks":[{"id":"kit-a","name":"Kit A","type":"drum","color":"gray",
            "keys":[{"key":36,"sound":"kick","gain":1.0,"plugins":[]}],"plugins":[]}]}"#,
        &[("kick.wav", 200, 0.25)],
    );
    let project = write_voice_project(
        &dir,
        r#""soundbank": "kit-a", "#,
        "[]",
        r#"[{"at":{"beats":0.0},"pitch":36,"velocity":100,"gate":{"beats":0.5}}]"#,
    );
    let plan = CarmaEngine::plan_playback(&project, true, None).unwrap();
    let mut engine = engine_with_lines(plan);
    let before = render_peak(&mut engine, 0, 128);
    assert!(
        (before.0 - 0.25).abs() < 0.01,
        "first plan peaks 0.25: {before:?}"
    );

    // Edit the sound asset and key gain after planning: the running plan
    // keeps its staged copy until reload/replan, then picks up both changes.
    write_constant_wav(&config::sounds_dir().join("kick.wav"), 200, 0.5);
    write_library_banks(
        r#"{"soundbanks":[{"id":"kit-a","name":"Kit A","type":"drum","color":"gray",
            "keys":[{"key":36,"sound":"kick","gain":2.0,"plugins":[]}],"plugins":[]}]}"#,
    );
    let staged = render_peak(&mut engine, 0, 128);
    assert!(
        (staged.0 - 0.25).abs() < 0.01,
        "edits must not apply mid-plan: {staged:?}"
    );
    engine.replan_session().unwrap();
    let after = render_peak(&mut engine, 0, 128);
    assert!(
        (after.0 - 1.0).abs() < 0.02,
        "reload applies new sample (0.5) x new key gain (2.0) = 1.0: {after:?}"
    );

    // An audio track carrying either selection field remains unread: both an
    // unknown soundbank and an unknown instrument do not fail the plan.
    let audio_dir = dir.join("audio");
    std::fs::create_dir_all(&audio_dir).unwrap();
    let audio_project = audio_dir.join("project.json");
    std::fs::write(
        &audio_project,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tracks": [
    { "id": "trk-a", "channel": { "soundbank": "missing-bank", "instrument": "missing-inst",
      "output": { "bus": "bus-master" } } }
  ],
  "buses": [
    { "id": "bus-master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();
    assert!(
        CarmaEngine::plan_playback(&audio_project, true, None).is_ok(),
        "audio tracks carrying soundbank/instrument stay unread"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn clipless_midi_track_selection_is_validated_at_plan() {
    ensure_catalog();
    let _lock = library_lock();
    let dir = std::env::temp_dir().join(format!("carma_clipless_midi_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_library(r#"{"sounds":[]}"#, r#"{"soundbanks":[]}"#, &[]);
    let project = dir.join("project.json");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &project,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "tracks": [
    { "id": "trk-m", "type": "midi", "channel": { "soundbank": "missing-bank", "output": { "bus": "bus-master" } }, "clips": [] }
  ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_playback(&project, true, None) {
        Ok(_) => panic!("a clipless midi track with an unknown soundbank must fail the plan"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("trk-m") && err.contains("missing-bank") && err.contains("soundbank"),
        "clipless midi selection error must name the track and soundbank: {err}"
    );

    std::fs::write(
        &project,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "tracks": [
    { "id": "trk-m", "type": "midi", "channel": { "soundbank": "missing-bank", "instrument": "tone", "output": { "bus": "bus-master" } }, "clips": [] }
  ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
    let err = match CarmaEngine::plan_playback(&project, true, None) {
        Ok(_) => panic!("mutually exclusive selections must fail even without clips"),
        Err(e) => e.to_string(),
    };
    assert!(
        err.contains("trk-m") && err.contains("channel"),
        "mutual exclusion error must name the track and channel: {err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

fn write_library_banks(soundbanks: &str) {
    std::fs::write(
        config::library_root().join("soundbanks/soundbanks.json"),
        soundbanks,
    )
    .unwrap();
}
