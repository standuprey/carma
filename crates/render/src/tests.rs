//! Headless render tests: determinism, the fake-sink live-path equality, the
//! range semantics, the click exclusion, midi through the seam and the
//! write-error cleanup. All run without hardware or a daemon.

use std::path::{Path, PathBuf};

use super::{
    render_offline, render_offline_with_factory, RecorderFactory, RenderFormat, RenderOptions,
};
use interfaces::{Recorder, RecorderError, CHANNELS};
use std::io::Write;

/// One 24-bit LSB (plus one for f32 rounding): the decoded mixdown's max
/// distance from the exact scaled source value.
const TOL: f32 = 2.0 / 8_388_607.0;

/// Unique temp dir per call (label + pid + counter), so parallel tests never
/// collide on the same path.
fn temp(label: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "carma_render_{}_{}_{}",
        label,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a constant-value stereo 24-bit 48k source wav named `name` into
/// `dir`, returning its absolute path as the project would reference it.
fn constant_wav(dir: &Path, name: &str, frames: usize, value: f32) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(dir).unwrap();
    let mut out = Vec::new();
    let body = frames * CHANNELS * 3;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + body as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&48_000u32.to_le_bytes());
    out.extend_from_slice(&(48_000u32 * 2 * 3).to_le_bytes());
    out.extend_from_slice(&6u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(body as u32).to_le_bytes());
    for _ in 0..frames {
        for _ in 0..CHANNELS {
            let v = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            out.extend_from_slice(&v.to_le_bytes()[..3]);
        }
    }
    std::fs::write(&path, out).unwrap();
    path
}

/// A minimal project document: one audio track with one clip at `clip_start`
/// ticks and `clip_length` ticks over a constant source, routed to a Master
/// bus; `extra` splices in additional top-level members (tempo/meter/playback/
/// metronome) between `sources` and `tracks`.
fn project_doc(source: &str, clip_start: u64, clip_length: u64, extra: &str) -> String {
    format!(
        r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "ports": {{ "outputs": [ {{ "alias": "out-1" }} ] }},
  "sources": [{{ "id": "src-1", "path": "{source}" }}],
  {extra}
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Drums",
      "channel": {{ "gain": {{ "id": "g-1", "value": 0.8 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {clip_start} }},
          "length": {{ "audio": {clip_length} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-1" }} }} }}
  ]
}}"#
    )
}

/// Writes `project_doc` into `dir/project.json` plus a constant source,
/// returning `dir/project.json`.
fn fixture(
    label: &str,
    clip_start: u64,
    clip_length: u64,
    source_frames: usize,
    source_value: f32,
    extra: &str,
) -> PathBuf {
    let dir = temp(label);
    let src = constant_wav(&dir, "src.wav", source_frames, source_value);
    let cfg = dir.join("project.json");
    std::fs::write(
        &cfg,
        project_doc(&src.display().to_string(), clip_start, clip_length, extra),
    )
    .unwrap();
    cfg
}

/// Ticks per second as the document's `ticks_per_second` declares.
const TICKS_PER_S: u64 = 282_240_000;

/// One `source` second, as the engine's tick math sees it.
const S: u64 = TICKS_PER_S;

/// Constant audio: a 0.25-value source starting at frame 0, 2 seconds long
/// (natural content end = 2 s).
fn defaults() -> PathBuf {
    fixture("default", 0, 2 * S, 4 * 48_000, 0.25, "")
}

/// Decodes a render output's body to f32 samples (interleaved stereo).
fn decode_wav(path: &Path) -> Vec<f32> {
    let wav = wav::parse_wav(path).unwrap();
    wav::decode_wav_frames(path, &wav).unwrap()
}

#[test]
fn rerun_is_byte_identical_and_mixdown_lands_named_after_the_project_folder() {
    let cfg = defaults();
    let a = render_offline(&cfg, &RenderOptions::default()).unwrap();
    let b = render_offline(&cfg, &RenderOptions::default()).unwrap();
    assert_eq!(a, b, "reruns must report the same output");
    assert_eq!(a.frames, 2 * 48_000, "must render both clip seconds");
    let bytes_a = std::fs::read(&a.mixdown).unwrap();
    let bytes_b = std::fs::read(&b.mixdown).unwrap();
    assert_eq!(bytes_a, bytes_b, "data bytes must be byte-identical");

    // Naming: the mixdown sits in <project>/render/ named after the project
    // folder (the folder holding project.json).
    let project_dir = cfg.parent().unwrap();
    let folder = project_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        a.mixdown,
        project_dir.join("render").join(format!("{folder}.wav")),
        "default output: <project>/render/<folder>.wav"
    );

    // 48 kHz / 24-bit stereo container.
    let h = wav::parse_wav(&a.mixdown).unwrap();
    assert_eq!(h.sample_rate, 48_000);
    assert_eq!(h.bits, 24);
    assert_eq!(h.channels, 2);
    assert_eq!(h.data_bytes, (2 * 48_000 * 2 * 3) as u64);

    // Content: the constant source scaled by the 0.8 track gain.
    let samples = decode_wav(&a.mixdown);
    let expected = 0.25 * 0.8;
    for (i, &s) in samples.iter().enumerate().take(48_000 * 2) {
        assert!(
            (s - expected).abs() <= TOL,
            "sample {i} must be the scaled source, got {s} vs {expected}"
        );
    }
}

#[test]
fn mixdown_byte_equals_the_fake_sink_live_playback_path_for_the_same_range() {
    use std::sync::OnceLock;
    // The fake sink appends raw f32 LE bytes to `CARMA_SINK_FILE`; serialise
    // the env access against parallel tests in this crate.
    static ENV_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    let _guard = ENV_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap();

    let cfg = defaults();
    // Render offline the natural range.
    let result = render_offline(&cfg, &RenderOptions::default()).unwrap();
    let mix = decode_wav(&result.mixdown);

    // The live fake-sink path for the same document and range: plan against
    // the fake surface (no device), run the playback worker, and read what
    // the fake sink recorded (its `CARMA_SINK_FILE` dump). The worker paces
    // on wall clock, so we stop as soon as it has played the frame count the
    // offline render produced, then compare the same frame span.
    let sink_file = temp("sinkfile").join("sink.bin");
    std::env::set_var("CARMA_SINK_FILE", &sink_file);
    let data_dir = temp("live_data");
    let catalogs = data_dir.join("devices/ports.json");
    std::fs::create_dir_all(catalogs.parent().unwrap()).unwrap();
    std::fs::write(
        &catalogs,
        r#"{"outputs":{"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]}}}"#,
    )
    .unwrap();
    std::env::set_var("CARMA_DATA_DIR", &data_dir);
    let result_live = {
        let mut plan = engine::CarmaEngine::plan_playback(&cfg, true, None).unwrap();
        plan.engine.run_playback(plan.lines).unwrap();
        for _ in 0..2000 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            if plan.engine.sink_frames_played() >= result.frames {
                break;
            }
        }
        plan.engine.stop_playback();
        let played = plan.engine.sink_frames_played();
        assert!(
            played >= result.frames,
            "fake sink must play the range: {played}"
        );
        std::fs::read(&sink_file).unwrap()
    };
    std::env::remove_var("CARMA_SINK_FILE");
    let mut live: Vec<f32> = result_live
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    live.truncate((result.frames as usize) * CHANNELS);
    assert_eq!(mix.len(), live.len());

    // The mixdown decodes to the same per-frame audio the fake-sink live path
    // played, within one 24-bit LSB (the live sink holds f32; the mixdown is
    // quantized to 24-bit PCM).
    let tol = 2.0 / 8_388_607.0;
    for (i, (&m, &l)) in mix.iter().zip(live.iter()).enumerate() {
        assert!(
            (m - l).abs() <= tol,
            "sample {i} differs: offline {m} vs live {l}"
        );
    }
    std::fs::remove_file(&sink_file).ok();
}

#[test]
fn natural_content_end_is_the_max_clip_audio_end_without_an_explicit_end() {
    // One clip at 1 s for 0.5 s: the natural end is 1.5 s without flags.
    let cfg = fixture(
        "natural",
        S,
        S / 2, // 1 s (ticks) ; 0.5 s (ticks)
        48_000,
        0.25,
        "",
    );
    let result = render_offline(&cfg, &RenderOptions::default()).unwrap();
    assert_eq!(
        result.frames,
        48_000 + 24_000,
        "must end at the clip audio end"
    );
    let samples = decode_wav(&result.mixdown);
    let expected = 0.25 * 0.8;
    // The clip plays at 1 s..1.5 s: silence before, the scaled tone inside.
    assert!(
        samples[..48_000 * CHANNELS].iter().all(|&s| s == 0.0),
        "before the clip must be silence"
    );
    for (i, &s) in samples[48_000 * CHANNELS..(48_000 + 24_000) * CHANNELS]
        .iter()
        .enumerate()
    {
        assert!((s - expected).abs() <= TOL, "sample {i}: {s} vs {expected}");
    }
}

#[test]
fn explicit_from_before_a_deferred_clip_renders_the_tone_only_inside() {
    // The same clip at 1 s; --from 0.5 s must still lead with silence.
    let cfg = fixture("fromdefer", S, S / 2, 48_000, 0.25, "");
    let result = render_offline(
        &cfg,
        &RenderOptions {
            from: Some("24000".into()),
            to: None,
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    assert_eq!(result.frames, 48_000 + 24_000 - 24_000); // 0.5 s..1.5 s
    let samples = decode_wav(&result.mixdown);
    let expected = 0.25 * 0.8;
    assert!(
        samples[..24_000 * CHANNELS].iter().all(|&s| s == 0.0),
        "0.5 s..1 s must be silence (clip starts at 1 s)"
    );
    for &s in &samples[24_000 * CHANNELS..] {
        assert!((s - expected).abs() <= TOL, "tone expected: {s}");
    }
}

#[test]
fn natural_content_end_resolves_midi_beat_ends_through_the_grid() {
    // A midi track with one clip whose note ends at beat 1 (at 0, gate 1)
    // under a 120 bpm map: the beat-end is beat 1 = 24000 frames
    // (sample_rate * 60 / bpm = 24000 per beat).
    let dir = temp("midiend");
    let cfg = dir.join("project.json");
    let doc = r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "tempo": [ { "bpm": 120 } ],
  "meter": [ { "numerator": 4 } ],
  "sources": [],
  "tracks": [
    {
      "id": "trk-midi",
      "name": "Keys",
      "type": "midi",
      "channel": { "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "mc-1",
          "position": { "beats": 0 },
          "content": { "type": "midi", "notes": [ { "at": { "beats": 0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 1 } } ] }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } }
  ]
}"#;
    std::fs::write(&cfg, doc).unwrap();
    let result = render_offline(&cfg, &RenderOptions::default()).unwrap();
    assert_eq!(
        result.frames, 24_000,
        "must end at the midi clip beat-end (beat 1)"
    );
}

#[test]
fn musical_and_frame_ranges_resolve() {
    let cfg = defaults();
    // --from 2.1.1 under 120 bpm/4/4 grid alone: bar 2 beat 1 = beat 4 = 2 s.
    let with_grid = fixture(
        "grid",
        0,
        4 * S,
        8 * 48_000,
        0.25,
        "\"tempo\": [{\"bpm\": 120}], \"meter\": [{\"numerator\": 4}],\n",
    );
    let _ = render_offline(&cfg, &RenderOptions::default()).unwrap();
    let from = engine::CarmaEngine::resolve_move(
        &engine::CarmaEngine::parse_move_position("2.1.1").unwrap(),
        &with_grid,
    )
    .unwrap();
    assert_eq!(from, 2 * 48_000, "bar 2 beat 1 under 120 bpm is 2 s");
    let rendered = render_offline(
        &with_grid,
        &RenderOptions {
            from: Some("2.1.1".into()),
            to: None,
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    // Natural end from 2.1.1: clip covers [0, 4 s), so to = 4 s, frames = 2 s.
    assert_eq!(rendered.frames, 2 * 48_000);

    // --to frame works as an exclusive end.
    let capped = render_offline(
        &cfg,
        &RenderOptions {
            from: None,
            to: Some("48000".into()),
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    assert_eq!(capped.frames, 48_000);

    // --bars counts whole bars from --from's bar (the containing bar is bar
    // 1 from frame 0): 2 bars at 120 bpm / 4/4 = 4 s.
    let barred = render_offline(
        &with_grid,
        &RenderOptions {
            from: None,
            to: None,
            bars: Some(2),
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    assert_eq!(barred.frames, 4 * 48_000);
}

#[test]
fn the_metronome_click_never_enters_any_render_output() {
    // Same project, once with an enabled metronome (maps + tones), once
    // without: the playback plan carries no click line, so the mixdowns must
    // be byte-identical.
    let cfg_a = fixture("click_off", 0, 2 * S, 48_000, 0.25, "");
    let cfg_b = fixture(
        "click_on",
        0,
        2 * S,
        48_000,
        0.25,
        "\"metronome\":{\"enabled\":true,\"count_off_bars\":0,\"first_beat\":{\"frequency_hz\":880,\"gain\":0.8},\"other_beats\":{\"frequency_hz\":440,\"gain\":0.6}},\n  \"tempo\":[{\"bpm\":120}], \"meter\":[{\"numerator\":4}],\n",
    );
    let a = render_offline(&cfg_a, &RenderOptions::default()).unwrap();
    let b = render_offline(&cfg_b, &RenderOptions::default()).unwrap();
    assert_eq!(
        std::fs::read(&a.mixdown).unwrap(),
        std::fs::read(&b.mixdown).unwrap(),
        "the metronome click must never enter the render output"
    );
}

#[test]
fn a_forever_loop_without_an_explicit_end_errors_with_a_hint_and_an_empty_range_errors() {
    // A forever loop covering the content, no --to/--bars: must error with a
    // hint naming --to or --bars, never render forever.
    let cfg = fixture(
        "forever",
        0,
        2 * S,
        48_000,
        0.25,
        "\"playback\": { \"loops\": [ { \"id\": \"lp-a\", \"start\": { \"audio\": 0 }, \"end\": { \"audio\": 282240000 }, \"repeat_count\": \"forever\", \"enabled\": true } ] },\n",
    );
    let err = render_offline(&cfg, &RenderOptions::default()).unwrap_err();
    assert!(
        err.contains("forever") && err.contains("--to") && err.contains("--bars"),
        "must error with a hint, got: {err}"
    );

    // The same project WITH an explicit --to renders the (bounded) range:
    // the loop covers [0, 1 s) forever; `--to 48000` bounds it to 1 s.
    let ok = render_offline(
        &cfg,
        &RenderOptions {
            from: None,
            to: Some("48000".into()),
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    assert_eq!(ok.frames, 48_000);

    // A forever loop that started BEFORE --from still loops forever inside the
    // range: positions past the loop's start fold cyclically, so the content
    // never ends and the same hint must fire (a start-inside-the-section
    // match, not merely an onset-inside-the-range match).
    let err3 = render_offline(
        &cfg,
        &RenderOptions {
            from: Some("24000".into()), // inside the [0, 1 s) forever section
            to: None,
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap_err();
    assert!(
        err3.contains("forever") && err3.contains("--to") && err3.contains("--bars"),
        "must error with a hint even when the loop started before --from, got: {err3}"
    );

    // Empty range: --to at or before the start errors.
    let err2 = render_offline(
        &cfg,
        &RenderOptions {
            from: Some("24000".into()),
            to: Some("24000".into()),
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap_err();
    assert!(err2.contains("empty range"), "got: {err2}");
}

#[test]
fn a_clipless_project_with_an_explicit_range_renders_silence() {
    let dir = temp("clipless");
    let cfg = dir.join("project.json");
    std::fs::write(
        &cfg,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [],
  "tracks": [],
  "buses": [],
  "playback": { "start": { "audio": 0 } }
}"#,
    )
    .unwrap();
    let r = render_offline(
        &cfg,
        &RenderOptions {
            from: None,
            to: Some("48000".into()),
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        },
    )
    .unwrap();
    assert_eq!(r.frames, 48_000);
    let samples = decode_wav(&r.mixdown);
    assert!(samples.iter().all(|&s| s == 0.0), "silence expected");

    // Without an explicit range the empty project is an empty range error.
    let err = render_offline(&cfg, &RenderOptions::default()).unwrap_err();
    assert!(err.contains("empty range"), "got: {err}");
}

#[test]
fn a_write_error_aborts_and_removes_the_partial_file() {
    let cfg = defaults();
    let project_dir = cfg.parent().unwrap();
    let mixdown = project_dir.join("render").join(format!(
        "{}.wav",
        project_dir.file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(project_dir.join("render")).unwrap();
    let budget = 12 * CHANNELS * 3; // fail after the first quantum
    let factory: RecorderFactory = Box::new(move |path| {
        let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
        let writer = FailAfterWriter::new(
            file,
            budget,
            std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device"),
        );
        let r =
            recorder::WavRecorder::from_writer(writer, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
        Ok(Box::new(r) as Box<dyn Recorder + Send>)
    });
    let err = render_offline_with_factory(&cfg, &RenderOptions::default(), factory).unwrap_err();
    assert!(
        err.contains("disk full") || err.contains("write failed"),
        "must surface the write failure, got: {err}"
    );
    assert!(
        !mixdown.exists(),
        "the partial file must be removed on abort"
    );
}

#[test]
fn a_finalize_error_aborts_and_removes_the_partial_file() {
    let cfg = defaults();
    let project_dir = cfg.parent().unwrap();
    let mixdown = project_dir.join("render").join(format!(
        "{}.wav",
        project_dir.file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(project_dir.join("render")).unwrap();
    let factory: RecorderFactory = Box::new(move |path| {
        let r = recorder::WavRecorder::open(path, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
        Ok(Box::new(FinalizeFailRecorder { inner: Box::new(r) }) as Box<dyn Recorder + Send>)
    });
    let err = render_offline_with_factory(&cfg, &RenderOptions::default(), factory).unwrap_err();
    assert!(
        err.contains("finalize"),
        "must surface the finalize failure, got: {err}"
    );
    assert!(
        !mixdown.exists(),
        "the partial file must be removed on a finalize failure"
    );
}

/// A recorder wrapper that forwards everything but fails `finalize` with a
/// fixed error — models a header-patch failure after all body writes landed,
/// so the render must remove the partial file exactly like a push error.
struct FinalizeFailRecorder {
    inner: Box<dyn Recorder + Send>,
}

impl Recorder for FinalizeFailRecorder {
    fn push(&mut self, buf: &[f32]) -> Result<(), RecorderError> {
        self.inner.push(buf)
    }
    fn finalize(&mut self) -> Result<(), RecorderError> {
        Err(RecorderError::Io("header patch write failed".into()))
    }
    fn frames_written(&self) -> u64 {
        self.inner.frames_written()
    }
}

/// A writer that accepts `budget` bytes then fails with `err` on the next
/// write, modeling disk-full (mirrors the engine tests' fail-after-writer).
struct FailAfterWriter {
    inner: std::io::BufWriter<std::fs::File>,
    budget: usize,
    error: std::io::Error,
    written: usize,
}

impl FailAfterWriter {
    fn new(file: std::fs::File, budget: usize, error: std::io::Error) -> Self {
        Self {
            inner: std::io::BufWriter::new(file),
            budget,
            error,
            written: 0,
        }
    }
}

impl std::io::Write for FailAfterWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() > self.budget {
            return Err(std::io::Error::new(
                self.error.kind(),
                self.error.to_string(),
            ));
        }
        let n = self.inner.write(buf)?;
        self.written += n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl std::io::Seek for FailAfterWriter {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl std::fmt::Debug for FailAfterWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FailAfterWriter")
            .field("budget", &self.budget)
            .field("written", &self.written)
            .finish()
    }
}

#[test]
fn midi_tracks_render_through_the_seam_with_the_tone_double() {
    let dir = temp("midi");
    let cfg = dir.join("project.json");
    std::fs::write(
        &cfg,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "tempo": [{"bpm": 120}],
  "meter": [{"numerator": 4}],
  "instruments": [],
  "sources": [],
  "tracks": [
    {
      "id": "trk-midi",
      "name": "Keys",
      "type": "midi",
      "channel": { "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "mc-1",
          "position": { "beats": 0 },
          "content": { "type": "midi", "notes": [ { "at": { "beats": 0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 2 } } ] }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } }
  ]
}"#,
    )
    .unwrap();
    let a = render_offline(&cfg, &RenderOptions::default()).unwrap();
    let b = render_offline(&cfg, &RenderOptions::default()).unwrap();
    assert_eq!(
        a.frames, 48_000,
        "note gate 2 beats at 120 bpm = 48000 frames"
    );
    assert_eq!(
        std::fs::read(&a.mixdown).unwrap(),
        std::fs::read(&b.mixdown).unwrap(),
        "midi render must be byte-identical on rerun"
    );
    let samples = decode_wav(&a.mixdown);
    assert!(
        samples.iter().any(|&s| s != 0.0),
        "the tone double must sound in the rendered midi"
    );
}

// ---- formats and pre-bus stems ----

/// A two-track project with a non-unity bus: two constant sources at
/// different values, one track at unity gain and one at 0.5 with a track pan,
/// Master bus at gain 0.5. `bus_gain` lets a test vary the bus to prove stems
/// carry track automation only.
fn two_track_fixture(bus_gain: f32) -> PathBuf {
    let dir = temp("twotrack");
    let src_a = constant_wav(&dir, "src-a.wav", 48_000, 0.25);
    let src_b = constant_wav(&dir, "src-b.wav", 48_000, -0.5);
    let doc = format!(
        r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-1" }} ] }},
  "sources": [
    {{ "id": "src-a", "path": "{}" }},
    {{ "id": "src-b", "path": "{}" }}
  ],
  "tracks": [
    {{
      "id": "trk-a",
      "name": "Kick",
      "channel": {{ "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-a",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": 282240000 }},
          "content": {{ "type": "audio", "source": "src-a", "offset": 0 }}
        }}
      ]
    }},
    {{
      "id": "trk-b",
      "name": "Snare",
      "channel": {{ "gain": {{ "value": 0.5 }}, "pan": {{ "value": -0.5 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-b",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": 282240000 }},
          "content": {{ "type": "audio", "source": "src-b", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "gain": {{ "value": {bus_gain} }}, "output": {{ "port": "out-1" }} }} }}
  ]
}}"#,
        src_a.display(),
        src_b.display()
    );
    let cfg = dir.join("project.json");
    std::fs::write(&cfg, doc).unwrap();
    cfg
}

fn wav_opts(output_dir: &Path) -> RenderOptions {
    RenderOptions {
        from: None,
        to: Some("48000".into()),
        bars: None,
        output_dir: Some(output_dir.to_path_buf()),
        format: RenderFormat::Wav,
    }
}

#[test]
fn format_flag_accepts_wav_ogg_mp3_and_unknown_values_error_naming_the_flag() {
    assert_eq!(RenderFormat::parse("wav").unwrap(), RenderFormat::Wav);
    assert_eq!(RenderFormat::parse("OGG").unwrap(), RenderFormat::Ogg);
    assert_eq!(RenderFormat::parse("mp3").unwrap(), RenderFormat::Mp3);
    let err = RenderFormat::parse("aiff").unwrap_err();
    assert!(err.contains("--format"), "must name the flag: {err}");
    let err = RenderFormat::parse("flac").unwrap_err();
    assert!(err.contains("--format"), "must name the flag: {err}");
}

#[test]
fn format_applies_to_the_mixdown_and_every_stem_with_the_same_extension() {
    let cfg = two_track_fixture(1.0);
    let out = temp("fmt_out");
    for fmt in [RenderFormat::Wav, RenderFormat::Ogg, RenderFormat::Mp3] {
        let opts = RenderOptions {
            from: None,
            to: Some("48000".into()),
            bars: None,
            output_dir: Some(out.join(fmt.ext()).to_path_buf()),
            format: fmt,
        };
        let r = render_offline(&cfg, &opts).unwrap();
        let ext = fmt.ext();
        assert!(
            r.mixdown.to_string_lossy().ends_with(ext),
            "mixdown must end .{ext}: {}",
            r.mixdown.display()
        );
        assert_eq!(r.stems.len(), 2, "two tracks with clips → two stems");
        for stem in &r.stems {
            assert!(
                stem.to_string_lossy().ends_with(ext),
                "stem must end .{ext}: {}",
                stem.display()
            );
            assert!(
                std::fs::metadata(stem).unwrap().len() > 0,
                "stem must be non-empty: {}",
                stem.display()
            );
        }
        assert!(
            std::fs::metadata(&r.mixdown).unwrap().len() > 0,
            "mixdown must be non-empty"
        );
    }
}

#[test]
fn stems_land_named_after_their_tracks() {
    let cfg = two_track_fixture(1.0);
    let out = temp("stem_names");
    let r = render_offline(&cfg, &wav_opts(&out)).unwrap();
    let names: Vec<String> = r
        .stems
        .iter()
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["kick".to_string(), "snare".to_string()]);
}

#[test]
fn a_track_named_like_the_project_folder_does_not_overwrite_the_mixdown() {
    // Project folder is the temp dir's own name; name a track to slugify to
    // exactly that folder so mixdown and stem would collide without seeding
    // the slug set with the mixdown stem.
    let dir = temp("slugcollide");
    let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
    let src = constant_wav(&dir, "src.wav", 48_000, 0.25);
    let cfg = dir.join("project.json");
    let doc = format!(
        r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-1" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "{}" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "{folder}",
      "channel": {{ "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "clip-1", "position": {{ "audio": 0 }}, "length": {{ "audio": 282240000 }}, "content": {{ "type": "audio", "source": "src-1", "offset": 0 }} }}
      ]
    }}
  ],
  "buses": [ {{ "id": "bus-master", "name": "Master", "channel": {{ "gain": {{ "value": 0.5 }}, "output": {{ "port": "out-1" }} }} }} ]
}}"#,
        src.display()
    );
    std::fs::write(&cfg, doc).unwrap();
    let r = render_offline(&cfg, &wav_opts(&temp("slug_out"))).unwrap();
    assert_eq!(r.stems.len(), 1);
    assert_ne!(r.mixdown, r.stems[0], "stem must not collide with mixdown");
    // The mixdown keeps the bus-applied content (gain 0.5), the pre-bus stem
    // the plain track gain.
    let mix = decode_wav(&r.mixdown);
    let stem = decode_wav(&r.stems[0]);
    assert!(
        (mix[0] - 0.125).abs() <= TOL,
        "mixdown must be intact: {}",
        mix[0]
    );
    assert!(
        (stem[0] - 0.25).abs() <= TOL,
        "stem must be pre-bus: {}",
        stem[0]
    );
}

#[test]
fn rerun_is_byte_identical_per_format() {
    let cfg = two_track_fixture(1.0);
    for fmt in [RenderFormat::Wav, RenderFormat::Ogg, RenderFormat::Mp3] {
        let a = render_offline(
            &cfg,
            &RenderOptions {
                to: Some("48000".into()),
                format: fmt,
                ..RenderOptions::default()
            },
        )
        .unwrap();
        // ogg: wait across a wall-clock second so the vendored encoder's
        // time-seeded serial would differ if the determinism fix were absent.
        if fmt == RenderFormat::Ogg {
            std::thread::sleep(std::time::Duration::from_millis(1100));
        }
        let b = render_offline(
            &cfg,
            &RenderOptions {
                to: Some("48000".into()),
                format: fmt,
                ..RenderOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read(&a.mixdown).unwrap(),
            std::fs::read(&b.mixdown).unwrap(),
            "{fmt:?} mixdown must rerun byte-identical"
        );
        assert_eq!(a.stems.len(), b.stems.len());
        for (sa, sb) in a.stems.iter().zip(b.stems.iter()) {
            assert_eq!(
                std::fs::read(sa).unwrap(),
                std::fs::read(sb).unwrap(),
                "{fmt:?} stem must rerun byte-identical: {}",
                sa.display()
            );
        }
    }
}

#[test]
fn stems_sum_with_the_bus_apply_to_the_mixdown_within_a_numeric_bound() {
    // A non-unity bus (0.5) with two tracks at different gains and a pan:
    // Σ stems (pre-bus, track automation only) then the bus applied must
    // equal the folded mixdown within f32 summation-order noise. The bound is
    // absolute at full scale — the fold distributes the linear bus exactly in
    // real math, so the distance is only rounding.
    let cfg = two_track_fixture(0.5);
    let out = temp("sum_eq");
    let r = render_offline(&cfg, &wav_opts(&out)).unwrap();
    assert_eq!(r.stems.len(), 2);
    let mixdown = decode_wav(&r.mixdown);
    let stem_a = decode_wav(&r.stems[0]);
    let stem_b = decode_wav(&r.stems[1]);
    // Rebuild expected = bus_apply(Σ stems): bus gain 0.5, pan 0 → (0.5, 0.5).
    let bound = 1e-6_f32;
    for i in 0..mixdown.len() {
        let sum = 0.5 * (stem_a[i] + stem_b[i]);
        assert!(
            (mixdown[i] - sum).abs() <= bound,
            "sample {i}: mixdown {} vs bus-applied stem sum {sum}",
            mixdown[i]
        );
    }
}

#[test]
fn stems_carry_track_automation_only_not_the_bus() {
    // Changing only the bus gain must not change the stems (pre-bus prints);
    // it must change the mixdown (which folds the bus).
    let cfg_a = two_track_fixture(1.0);
    let cfg_b = two_track_fixture(0.25);
    let out_a = temp("bus1");
    let out_b = temp("bus2");
    let ra = render_offline(&cfg_a, &wav_opts(&out_a)).unwrap();
    let rb = render_offline(&cfg_b, &wav_opts(&out_b)).unwrap();
    assert_eq!(ra.stems.len(), rb.stems.len());
    for (sa, sb) in ra.stems.iter().zip(rb.stems.iter()) {
        assert_eq!(
            std::fs::read(sa).unwrap(),
            std::fs::read(sb).unwrap(),
            "stem {} must be bus-independent",
            sa.display()
        );
    }
    assert_ne!(
        std::fs::read(&ra.mixdown).unwrap(),
        std::fs::read(&rb.mixdown).unwrap(),
        "the mixdown folds the bus, so it must change with bus gain"
    );
}

#[test]
fn a_write_error_cleans_up_per_format() {
    // ogg/mp3 encoders stream pages/frames as windows arrive, so a write
    // failure surfaces during push (or finalize) and the render driver must
    // remove the partial file exactly like the wav path.
    let cfg = two_track_fixture(1.0);
    for fmt in [RenderFormat::Ogg, RenderFormat::Mp3] {
        let project_dir = cfg.parent().unwrap();
        let render_dir = project_dir.join("render");
        let mixdown = render_dir.join(format!(
            "{}.{}",
            project_dir.file_name().unwrap().to_string_lossy(),
            fmt.ext()
        ));
        std::fs::create_dir_all(&render_dir).unwrap();
        // The factory creates the real output file (so a partial exists) but
        // hands the encoder a writer that fails on the first byte, exactly
        // like a disk that fills mid-render, and the render driver must
        // remove the partial file like the wav path.
        let factory: RecorderFactory = Box::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let rec: Box<dyn Recorder + Send> = match fmt {
                RenderFormat::Ogg => {
                    Box::new(encode::OggRecorder::from_writer(FailThenFlush { file })?)
                }
                RenderFormat::Mp3 => {
                    Box::new(encode::Mp3Recorder::from_writer(FailThenFlush { file })?)
                }
                RenderFormat::Wav => unreachable!(),
            };
            Ok(rec)
        });
        let opts = RenderOptions {
            to: Some("48000".into()),
            format: fmt,
            ..RenderOptions::default()
        };
        let err = render_offline_with_factory(&cfg, &opts, factory).unwrap_err();
        assert!(
            err.contains("write failed") || err.contains("finalize"),
            "must surface the write failure, got: {err}"
        );
        assert!(
            !mixdown.exists(),
            "the {fmt:?} partial file must be removed on a finalize failure"
        );
    }
}

/// The compiled test-clap library, found by walking up from this test binary
/// to the profile (the workspace builds the dev-dependency cdylib there).
fn test_clap_library() -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let mut dir = exe.parent().expect("exe directory").to_path_buf();
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    loop {
        let candidate = dir.join("libtest_clap.so");
        if candidate.exists() {
            if let Ok(mtime) = std::fs::metadata(&candidate).and_then(|m| m.modified()) {
                if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                    best = Some((candidate, mtime));
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(dir.join("build")) {
            for entry in entries.flatten() {
                if entry.path().ends_with("test-clap")
                    || entry.path().file_name().is_some_and(|n| n == "test-clap")
                {
                    if let Ok(hashes) = std::fs::read_dir(entry.path()) {
                        for hash in hashes.flatten() {
                            let out = hash.path().join("out").join("libtest_clap.so");
                            if out.exists() {
                                if let Ok(mtime) =
                                    std::fs::metadata(&out).and_then(|m| m.modified())
                                {
                                    if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                                        best = Some((out, mtime));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !dir.pop() {
            break;
        }
    }
    best.map(|(c, _)| c)
        .unwrap_or_else(|| panic!("libtest_clap.so not found above {}", exe.display()))
}

#[test]
fn a_registered_clap_instrument_renders_its_delayed_tail_in_mixdown_and_stem() {
    let dir = temp("claptail");
    let plugin = dir.join("tail.clap");
    std::fs::copy(test_clap_library(), &plugin).unwrap();
    let cfg = dir.join("project.json");
    std::fs::write(
        &cfg,
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "tempo": [{{ "bpm": 120 }}],
  "meter": [{{ "numerator": 4 }}],
  "ports": {{ "outputs": [ {{ "alias": "out-1" }} ] }},
  "instruments": [ {{ "id": "clap-tail", "format": "clap", "path": "{}", "plugin": "dev.carma.test-clap-tail" }} ],
  "sources": [],
  "tracks": [
    {{
      "id": "trk-tail",
      "name": "Tail",
      "type": "midi",
      "channel": {{ "instrument": "clap-tail", "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "mc-1", "position": {{ "beats": 0 }}, "content": {{ "type": "midi", "notes": [ {{ "at": {{ "beats": 0 }}, "pitch": 60, "velocity": 100, "gate": {{ "beats": 1 }} }} ] }} }}
      ]
    }}
  ],
  "buses": [ {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-1" }} }} }} ]
}}"#,
            plugin.display()
        ),
    )
    .unwrap();
    let r = render_offline(&cfg, &RenderOptions::default()).unwrap();
    // 120 bpm: note gate 1 beat = 0..0.5 s (frames 0..24000); clap-tail repeats
    // it 1 s later at half gain (frames 48000..72000). The natural end extends
    // past the note content to include the whole delayed echo.
    assert!(
        r.frames >= 71_000,
        "natural end must include the delayed tail, got {} frames",
        r.frames
    );
    for path in [&r.mixdown, &r.stems[0]] {
        let samples = decode_wav(path);
        let peak = |start: usize, end: usize| -> f32 {
            samples[start * CHANNELS..end * CHANNELS]
                .iter()
                .map(|s| s.abs())
                .fold(0.0f32, f32::max)
        };
        let note = peak(0, 24_000);
        let echo = peak(48_000, r.frames as usize);
        assert!(
            note > 0.1,
            "{}: note must sound, peak {note}",
            path.display()
        );
        assert!(
            echo > 0.05,
            "{}: delayed tail must sound at 1 s, peak {echo}",
            path.display()
        );
        assert!(
            (echo - note * 0.5).abs() < 0.05,
            "{}: echo must land at half gain ({echo} vs note {note})",
            path.display()
        );
    }
}

/// A writer that fails every write but lets the file exist, modeling a disk
/// that fills mid-finalize.
struct FailThenFlush {
    file: std::fs::File,
}

impl Write for FailThenFlush {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            "no space left on device",
        ))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}
