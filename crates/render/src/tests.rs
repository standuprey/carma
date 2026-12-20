//! Headless render tests: determinism, the fake-sink live-path equality, the
//! range semantics, the click exclusion, midi through the seam and the
//! write-error cleanup. All run without hardware or a daemon.

use std::path::{Path, PathBuf};

use super::{render_offline, render_offline_with_factory, RecorderFactory, RenderOptions};
use interfaces::{Recorder, RecorderError, CHANNELS};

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
  "ports": {{ "outputs": [ {{ "id": "out-1", "name": "fake-headphones" }} ] }},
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
