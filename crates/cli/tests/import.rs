//! Command-boundary scenarios for `carma import`: converting WAV and
//! compressed audio files into the global `lib/audios/` library as 48 kHz /
//! 24-bit PCM WAV, appending project `{id, audio}` source refs, the copy-cheap
//! path for already-48k/24-bit files, `-1`/`-2` media dedup, and the fail-fast
//! corrupt-input path that leaves the library and document untouched. Every scenario runs `carma` as a
//! subprocess with `CARMA_CAPTURE=fake`, so no PipeWire device or daemon is
//! needed (except the `send play` step, which spawns the daemon like
//! `play.rs`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_import_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Writes a 44-byte-header WAV at `rate`/`bits` with `frames` per channel of
/// constant 24-bit amplitude `value`, interleaved stereo.
fn write_wav(path: &Path, rate: u32, bits: u16, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes_per_sample = usize::from(bits / 8);
    let body_len = frames * 2 * bytes_per_sample;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2 * u32::from(bits / 8)).to_le_bytes());
    bytes.extend_from_slice(&(2 * bits / 8).to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    let scaled = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
    for _ in 0..frames * 2 {
        bytes.extend_from_slice(&scaled.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

/// Reads the rate/channels/bits/frames straight out of a 44-byte WAV header.
fn wav_header(path: &Path) -> (u32, u16, u16, u64) {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.len() >= 44, "{} truncated", path.display());
    let u16le = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
    let u32le = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let rate = u32le(24);
    let channels = u16le(22);
    let bits = u16le(34);
    let data_size = u32le(40);
    let frames = data_size / (channels * bits / 8) as u32;
    (rate, channels, bits, u64::from(frames))
}

/// A project with no sources and one clip already referencing the source id
/// `beats` (created by importing a file named `beats.wav`), so imported files
/// are immediately clippable. `path` is the project.json's own path.
fn write_project(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "import test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [],
    "outputs": [ { "alias": "out-main" } ]
  },
  "sources": [],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-1", "position": { "audio": 0 }, "length": { "audio": 28224000 }, "content": { "type": "audio", "source": "beats", "offset": 0 } }
      ]
    }
  ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
}

fn carma(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .output()
        .expect("carma must run")
}

fn data_root() -> PathBuf {
    PathBuf::from(std::env::var("CARMA_DATA_DIR").unwrap())
}

fn sources_of(config: &Path) -> serde_json::Value {
    use interfaces::Config;
    let cfg = config::FileConfig::open(config).unwrap();
    serde_json::to_value(cfg.root().get("sources").unwrap().clone()).unwrap()
}

#[test]
fn import_converts_mixed_formats_into_media_and_registers_sources() {
    ensure_catalog();
    let dir = scratch("mixed");
    let config = dir.join("project.json");
    write_project(&config);

    // A 1 s 44.1k/16-bit stereo WAV plus the mp3 fixture and a flac fixture
    // copied under its own stem (the fixture itself is named tone44.*).
    let beats = dir.join("beats.wav");
    write_wav(&beats, 44_100, 16, 44_100, 0.25);
    let mp3 = fixtures().join("tone44.mp3");
    let flac = dir.join("percussion.flac");
    std::fs::copy(fixtures().join("tone44.flac"), &flac).unwrap();

    let out = carma(
        &dir,
        &[
            "import",
            beats.to_str().unwrap(),
            mp3.to_str().unwrap(),
            flac.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "import must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("imported lib/audios/beats.wav (converted: 44100 Hz -> 48000 Hz"),
        "converted line names the target and rates: {stdout}"
    );
    assert!(
        stdout.contains("imported lib/audios/tone44.wav"),
        "mp3 import line: {stdout}"
    );
    assert!(
        stdout.contains("imported lib/audios/percussion.wav"),
        "flac import line: {stdout}"
    );

    // Header facts of every converted file: 48 kHz / 24-bit stereo. The WAV
    // converts exactly (1 s @ 44.1k -> 48000 frames); mp3 frame padding keeps
    // the decoded length near, not exactly, 11025 frames.
    let data = data_root();
    let (rate, channels, bits, beats_frames) = wav_header(&data.join("lib/audios/beats.wav"));
    assert_eq!((rate, channels, bits), (48_000, 2, 24));
    assert_eq!(
        beats_frames, 48_000,
        "44.1k 1s converts to exactly 48000 frames"
    );
    for file in ["tone44.wav", "percussion.wav"] {
        let (rate, channels, bits, got) = wav_header(&data.join("lib/audios").join(file));
        assert_eq!((rate, channels, bits), (48_000, 2, 24), "{file} header");
        assert!(
            (got as i64 - 12_000).abs() <= 600,
            "{file} frames ~= 12000, got {got}"
        );
    }

    // project.json gained one `{id, audio}` ref per import; the global
    // audio catalog holds their metadata.
    let sources = sources_of(&config);
    let arr = sources.as_array().unwrap();
    assert_eq!(arr.len(), 3, "one entry per imported file: {sources}");
    let beats_entry = arr
        .iter()
        .find(|s| s.get("audio") == Some(&serde_json::json!("beats")))
        .expect("beats entry present");
    assert_eq!(beats_entry["id"], "beats");
    assert!(beats_entry.get("path").is_none(), "library ref has no path");
    let audio = config::library::get_audio("beats").unwrap();
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.frames, 48_000);

    // A following session resolves the imported source: `send play` starts a
    // one-line playback session against the daemon.
    let runtime = dir.join("runtime");
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket_path(&dir, &runtime));
    let play = carma(&dir, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play with the imported source must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );
    let play_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&play.stdout).trim()).unwrap();
    assert_eq!(play_json, serde_json::json!({"lines": 1}));
    kill_int(&mut child);
    wait_exit(&mut child);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_copies_an_already_48k_24bit_wav_without_reencoding() {
    ensure_catalog();
    let dir = scratch("copy");
    std::fs::create_dir_all(dir.join("proj")).unwrap();
    let config = dir.join("proj/project.json");
    write_project(&config);

    let src = dir.join("already.wav");
    write_wav(&src, 48_000, 24, 960, 0.5);
    let original = std::fs::read(&src).unwrap();

    let out = carma(
        &dir,
        &[
            "import",
            src.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "import must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("imported lib/audios/already.wav (copied:"),
        "the copy path must say copied: {stdout}"
    );
    assert!(
        !stdout.contains("converted"),
        "a 48k/24-bit input must not be re-encoded: {stdout}"
    );

    let target = data_root().join("lib/audios/already.wav");
    assert_eq!(
        std::fs::read(&target).unwrap(),
        original,
        "the 48k/24-bit input is copied byte-for-byte"
    );
    let sources = sources_of(&config);
    assert_eq!(sources.as_array().unwrap().len(), 1);
    assert_eq!(sources[0]["audio"], "already");
    assert_eq!(config::library::get_audio("already").unwrap().frames, 960);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_dedupes_colliding_names_and_protects_media_originals() {
    ensure_catalog();
    let dir = scratch("names");
    std::fs::create_dir_all(dir.join("proj")).unwrap();
    let config = dir.join("proj/project.json");
    write_project(&config);

    // First import: media/loop.wav.
    let loop_a = dir.join("a/loop.wav");
    write_wav(&loop_a, 44_100, 16, 44_100, 0.25);
    let out = carma(
        &dir,
        &[
            "import",
            loop_a.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "first import: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data = data_root();
    let first = std::fs::read(data.join("lib/audios/loop.wav")).unwrap();

    // A second file with the same basename gets the -1 suffix.
    let loop_b = dir.join("b/loop.wav");
    write_wav(&loop_b, 48_000, 24, 480, 0.25);
    let out = carma(
        &dir,
        &[
            "import",
            loop_b.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "second import: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("imported lib/audios/loop-1.wav"),
        "a colliding name gets -1: {stdout}"
    );

    // Importing the library file itself copies it to the next deduped name
    // and leaves the original byte-for-byte.
    let out = carma(
        &dir,
        &[
            "import",
            data.join("lib/audios/loop.wav").to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "library-original import: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("imported lib/audios/loop-2.wav"),
        "a third colliding name gets -2: {stdout}"
    );
    assert_eq!(
        std::fs::read(data.join("lib/audios/loop.wav")).unwrap(),
        first,
        "the library original is preserved"
    );

    let sources = sources_of(&config);
    assert_eq!(sources.as_array().unwrap().len(), 3, "{sources}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_a_corrupt_input_fails_and_leaves_the_document_untouched() {
    ensure_catalog();
    let dir = scratch("corrupt");
    std::fs::create_dir_all(dir.join("proj")).unwrap();
    let config = dir.join("proj/project.json");
    write_project(&config);
    let before = std::fs::read(&config).unwrap();

    let bad = dir.join("broken.txt");
    std::fs::write(&bad, b"this is not audio at all").unwrap();

    let out = carma(
        &dir,
        &[
            "import",
            bad.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        !out.status.success(),
        "a corrupt input must fail the import"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("broken.txt"),
        "the error names the bad file: {stderr}"
    );

    assert_eq!(
        std::fs::read(&config).unwrap(),
        before,
        "a failed import leaves project.json untouched"
    );
    assert!(
        !dir.join("proj/media").exists(),
        "no media file may be written for a corrupt input"
    );
    assert!(
        !data_root().join("lib/audios/broken.wav").exists()
            && !data_root().join("lib/audios/.incoming").exists(),
        "no library file may be written for a corrupt input"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_without_files_is_a_usage_error() {
    ensure_catalog();
    let dir = scratch("usage");
    std::fs::create_dir_all(dir.join("proj")).unwrap();
    write_project(&dir.join("proj/project.json"));
    let out = carma(
        &dir,
        &[
            "import",
            "-c",
            dir.join("proj/project.json").to_str().unwrap(),
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "missing files are a usage error"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("import needs at least one file"),
        "{stderr}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- daemon helpers for the post-import `send play` step (mirrors play.rs) ---

/// The socket path the daemon computes for a project: the project folder's
/// name under `<runtime>/carma/` (mirrors `daemon.rs`/`play.rs`).
fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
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

fn kill_int(child: &mut Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill -INT must run");
    assert!(status.success());
}

fn wait_exit(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success(), "daemon must exit cleanly: {status:?}");
                return;
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => panic!("daemon did not exit in time"),
            Err(e) => panic!("wait failed: {e}"),
        }
    }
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
const LABEL: &str = "import";
