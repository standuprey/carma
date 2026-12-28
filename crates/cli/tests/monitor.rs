//! Command-boundary scenarios for recording a system monitor through an
//! output alias: selecting the fake sink's output alias captures that sink's
//! monitor stream rather than a sine input, and the take WAV contains the
//! click only when it is routed to the monitored sink. Every scenario runs the
//! real binary with `CARMA_CAPTURE=fake`, so no PipeWire device or daemon is
//! needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_mon_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn media_wavs(dir: &Path) -> Vec<PathBuf> {
    let media = dir.join("media");
    if !media.exists() {
        return Vec::new();
    }
    std::fs::read_dir(&media)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("take_"))
        })
        .collect()
}

/// Resolves the last registered take source's global audio file.
fn source_audio_file(dir: &Path) -> PathBuf {
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    let audio_id = doc["sources"]
        .as_array()
        .and_then(|s| s.last())
        .and_then(|s| s["audio"].as_str())
        .expect("take source has an audio ref");
    let audio = config::library::get_audio(audio_id).expect("global audio entry");
    config::library::audio_file(&audio)
}

/// Decodes the 24-bit PCM body of a WAV as interleaved stereo f32.
fn wav_samples(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let body = &bytes[44..];
    let mut out = Vec::with_capacity(body.len() / 3);
    for chunk in body.as_chunks::<3>().0 {
        let mut raw =
            i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
        if raw & 0x800000 != 0 {
            raw -= 0x1000000;
        }
        out.push(raw as f32 / 8_388_607.0);
    }
    out
}

/// Decodes the raw f32 LE blocks `FakeOutputSink` appends to `CARMA_SINK_FILE`.
fn sink_samples(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Writes a constant-amplitude 24-bit 48k stereo WAV fixture.
fn write_constant_wav(path: &Path, frames: usize, value: f32) {
    let mut r = recorder::WavRecorder::open(path, 48_000, 2).unwrap();
    let mut left = frames;
    while left > 0 {
        let n = left.min(4096);
        let mut buf = Vec::with_capacity(n * 2);
        for _ in 0..n {
            buf.extend_from_slice(&[value, value]);
        }
        interfaces::Recorder::push(&mut r, &buf).unwrap();
        left -= n;
    }
    interfaces::Recorder::finalize(&mut r).unwrap();
}

/// Project with a clip routed to Fake Speakers; the output alias `out-spk`
/// captures that sink's monitor.
fn write_clip_monitor_project(dir: &Path) {
    std::fs::create_dir_all(dir.join("media")).unwrap();
    write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [
      { "alias": "in" }
    ],
    "outputs": [
      { "alias": "out-spk" },
      { "alias": "out-hp" }
    ]
  },
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 0.5 }, "output": { "bus": "bus-master" } },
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
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-spk" } } }
  ]
}"#,
    )
    .unwrap();
}

/// Project with a clipless metronome routed to `out_port`; the output alias
/// selects its sink monitor.
fn write_metronome_monitor_project(dir: &Path, out_port: &str) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [
      {{ "alias": "in" }}
    ],
    "outputs": [
      {{ "alias": "out-spk" }},
      {{ "alias": "out-hp" }}
    ]
  }},
  "metronome": {{
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {{ "frequency_hz": 880, "gain": 0.8 }},
    "other_beats": {{ "frequency_hz": 440, "gain": 0.6 }},
    "output": {{ "port": "{out_port}" }}
  }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 240.0 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ]
}}"#
        ),
    )
    .unwrap();
}

fn record_then_sigint(
    dir: &Path,
    args: &[&str],
    wait_ms: u64,
    extra_env: &[(&str, &str)],
) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_carma"));
    cmd.env("CARMA_CAPTURE", "fake")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let child = cmd.spawn().expect("carma binary must start");
    std::thread::sleep(Duration::from_millis(wait_ms));
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill must run");
    assert!(kill.success(), "SIGINT must be deliverable");
    child.wait_with_output().expect("carma must exit")
}

#[test]
fn record_monitor_captures_the_fake_sink_stream_exactly() {
    ensure_catalog();
    let dir = scratch("exact");
    write_clip_monitor_project(&dir);
    let sink = dir.join("sink.f32");
    let out = record_then_sigint(
        &dir,
        &["record", "-p", "out-spk", "-o", "external.wav"],
        450,
        &[("CARMA_SINK_FILE", sink.to_str().unwrap())],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "monitor record must exit 0\n{stdout}");

    let wav = wav_samples(&dir.join("external.wav"));
    let rendered = sink_samples(&sink);
    assert!(!wav.is_empty(), "monitor take must record frames");
    assert!(
        !rendered.is_empty(),
        "the fake sink must have rendered the clip"
    );
    assert_eq!(
        wav.len(),
        rendered.len(),
        "monitor WAV and sink stream must carry the same frame span"
    );
    let tol = 2.0 / 8_388_607.0;
    for (i, (&got, &want)) in wav.iter().zip(rendered.iter()).enumerate() {
        assert!(
            (got - want).abs() <= tol,
            "sample {i} differs from the fake sink stream: {got} vs {want}"
        );
    }
    assert!(
        rendered.iter().any(|s| (s - 0.125).abs() < 1e-6),
        "the clip must reach Fake Speakers"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn monitor_take_contains_the_click_only_when_routed_to_that_sink() {
    ensure_catalog();
    let same = scratch("click_same");
    write_metronome_monitor_project(&same, "out-spk");
    let out = record_then_sigint(
        &same,
        &["record", "-p", "out-spk", "-o", "same.wav"],
        300,
        &[],
    );
    assert!(
        out.status.success(),
        "same-sink monitor record must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let same_wav = wav_samples(&same.join("same.wav"));
    assert!(
        same_wav.iter().any(|s| s.abs() > 1e-3),
        "click routed to the monitored sink must land in the take WAV"
    );

    let away = scratch("click_away");
    write_metronome_monitor_project(&away, "out-hp");
    let out = record_then_sigint(
        &away,
        &["record", "-p", "out-spk", "-o", "clean.wav"],
        300,
        &[],
    );
    assert!(
        out.status.success(),
        "clean-route monitor record must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let clean_wav = wav_samples(&away.join("clean.wav"));
    assert!(
        clean_wav.iter().all(|s| s.abs() < 1e-5),
        "click routed to another sink must stay out of this monitor's WAV"
    );

    let _ = std::fs::remove_dir_all(&same);
    let _ = std::fs::remove_dir_all(&away);
}

fn spawn_daemon(dir: &Path, runtime: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["daemon"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("CARMA_CAPTURE", "fake")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma daemon must start")
}

fn wait_for_socket(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("daemon did not bind {}", path.display());
}

fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

#[test]
fn daemon_send_record_accepts_an_output_alias_monitor() {
    ensure_catalog();
    let dir = scratch("daemon");
    let runtime = scratch("daemon_runtime");
    write_clip_monitor_project(&dir);
    let socket = socket_path(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", "record", "-p", "out-spk"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .output()
        .expect("carma must run");
    assert!(
        rec.status.success(),
        "daemon monitor record must start: {}",
        String::from_utf8_lossy(&rec.stderr)
    );
    std::thread::sleep(Duration::from_millis(300));
    let stop = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", "stop"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .output()
        .expect("carma must run");
    assert!(
        stop.status.success(),
        "daemon monitor stop must succeed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );

    let wav = source_audio_file(&dir);
    assert!(wav.exists(), "daemon monitor take must write one WAV");
    assert!(
        media_wavs(&dir).is_empty(),
        "registered take moves out of project media"
    );
    let samples = wav_samples(&wav);
    assert!(!samples.is_empty(), "daemon monitor take must not be empty");
    assert!(
        samples.iter().all(|s| (s - 0.125).abs() < 1e-4),
        "daemon monitor take must capture the Fake Speakers clip stream"
    );

    let kill = Command::new("kill")
        .args(["-INT", &daemon.id().to_string()])
        .status()
        .expect("kill must run");
    assert!(kill.success());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match daemon.try_wait().unwrap() {
            Some(status) => {
                assert!(status.success(), "daemon must exit cleanly: {status:?}");
                break;
            }
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            None => panic!("daemon did not exit in time"),
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&runtime);
}

/// Writes a catalog under `dir` so a scenario can run with custom bindings.
fn write_catalog(dir: &Path, json: &str) {
    let path = dir.join("devices/ports.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, json).unwrap();
}

fn carma_with_data(dir: &Path, data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .env("CARMA_CAPTURE", "fake")
        .env("CARMA_DATA_DIR", data)
        .args(args)
        .current_dir(dir)
        .output()
        .expect("carma must run")
}

#[test]
fn output_alias_resolution_errors_are_explicit() {
    // Bound output alias whose sink key is absent.
    let dir = scratch("err_sink");
    write_clip_monitor_project(&dir);
    let data = scratch("err_sink_data");
    write_catalog(
        &data,
        r#"{"inputs":{"in":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{"out-spk":{"device_key":"fake-missing","device":"Gone Speakers","channels":[1,2]}}}"#,
    );
    let out = carma_with_data(&dir, &data, &["record", "-p", "out-spk"]);
    assert!(!out.status.success(), "missing sink must fail fast");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("output alias \"out-spk\"")
            && stderr.contains("fake-missing")
            && stderr.contains("fake-headphones")
            && stderr.contains("fake-speakers"),
        "missing sink must name the alias and live outputs: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty());

    // Bound output alias whose live sink has no monitor.
    let dir = scratch("err_mon");
    write_clip_monitor_project(&dir);
    let data = scratch("err_mon_data");
    write_catalog(
        &data,
        r#"{"inputs":{"in":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{"out-hp":{"device_key":"fake-headphones","device":"Renamed Headphones","channels":[1,2]}}}"#,
    );
    let out = carma_with_data(&dir, &data, &["record", "-p", "out-hp"]);
    assert!(!out.status.success(), "sink without monitor must fail fast");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("output alias \"out-hp\"") && stderr.contains("fake-headphones"),
        "missing monitor must name the alias and sink: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty());

    // Missing output binding.
    let dir = scratch("err_bind");
    write_clip_monitor_project(&dir);
    let data = scratch("err_bind_data");
    write_catalog(
        &data,
        r#"{"inputs":{"in":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{}}"#,
    );
    let out = carma_with_data(&dir, &data, &["record", "-p", "out-spk"]);
    assert!(
        !out.status.success(),
        "missing output binding must fail fast"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("missing binding for output alias \"out-spk\"")
            && stderr.contains("fake-headphones")
            && stderr.contains("fake-speakers"),
        "missing binding must name the alias and live outputs: {stderr}"
    );

    // Alias present in both input and output directions.
    let dir = scratch("err_ambig");
    write_clip_monitor_project(&dir);
    std::fs::write(
        dir.join("project.json"),
        r#"{"ports":{"inputs":[{"alias":"x"}],"outputs":[{"alias":"x"}]}}"#,
    )
    .unwrap();
    let data = scratch("err_ambig_data");
    write_catalog(
        &data,
        r#"{"inputs":{"x":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]}},"outputs":{"x":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#,
    );
    let out = carma_with_data(&dir, &data, &["record", "-p", "x"]);
    assert!(
        !out.status.success(),
        "cross-direction alias must fail fast"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("ambiguous") && stderr.contains("\"x\""),
        "ambiguity must name the alias: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&data);
}

/// Shared fake-device binding catalog for command-boundary tests; sets the
/// data root once so child processes resolve aliases without a PipeWire daemon.
fn ensure_catalog() {
    use std::sync::OnceLock;
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("carma_cli_data_{}_{}", std::process::id(), LABEL));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("devices/ports.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, CATALOG_JSON).unwrap();
        std::env::set_var("CARMA_DATA_DIR", &dir);
    });
}
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "monitor";
