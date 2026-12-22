//! Command-boundary scenarios for `carma create audio-track` and `carma send
//! record --track <audio-id>`: scaffolding an audio track (with `--source`
//! one playable clip at position 0), the fail-fast unknown-bus/unknown-source
//! paths, and the daemon recording into the track whose stop appends the
//! take's WAV as a clip at the take-start position. The create path is a
//! direct document write (no daemon); the record path runs the real daemon
//! and CLI as subprocesses with `CARMA_CAPTURE=fake`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "carma_audio_track_{}_{}",
        label,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_CAPTURE", "fake")
        .output()
        .unwrap()
}

/// A minimal project with one Master bus routed to an output port and one
/// fake input, safe to record/play headless: ports surface, tempo/meter,
/// empty tracks.
fn write_project(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-1" } ]
  },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "sources": [],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "gain": { "value": 1.0 }, "output": { "port": "out-1" } } }
  ],
  "tracks": []
}"#,
    )
    .unwrap();
    path
}

#[test]
fn create_audio_track_appends_a_playable_track_to_project_json() {
    ensure_catalog();
    let dir = scratch("ok");
    let path = write_project(&dir, "project.json");

    let out = carma(&dir, &["create", "audio-track"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!id.is_empty(), "the command must print the new track id");

    let text = std::fs::read_to_string(&path).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tracks = doc["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["id"], id);
    assert_eq!(tracks[0]["type"], "audio");
    assert_eq!(tracks[0]["name"], "Audio Track");
    assert_eq!(tracks[0]["channel"]["output"]["bus"], "bus-master");
    assert_eq!(tracks[0]["channel"]["gain"]["value"], 1.0);
    assert_eq!(tracks[0]["clips"], serde_json::json!([]));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_audio_track_with_source_scaffolds_a_playable_clip_at_position_zero() {
    ensure_catalog();
    let dir = scratch("src");
    let path = write_project(&dir, "project.json");
    // A source with its full recorded length, like a just-finished take.
    let mut doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    doc["sources"] = serde_json::json!([
        { "id": "take_1", "path": "media/take_1.wav", "sample_rate": 48000, "channels": 2, "frames": 48000 }
    ]);
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let out = carma(
        &dir,
        &[
            "create",
            "audio-track",
            "--source",
            "take_1",
            "--output",
            "bus-master",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let track = &doc["tracks"][0];
    assert_eq!(track["channel"]["output"]["bus"], "bus-master");
    let clips = track["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1, "one clip is scaffolded with the source");
    assert_eq!(clips[0]["position"]["audio"], 0);
    // The source's full 48000 frames at 5880 ticks/frame.
    assert_eq!(clips[0]["length"]["audio"], 282_240_000);
    assert_eq!(clips[0]["content"]["type"], "audio");
    assert_eq!(clips[0]["content"]["source"], "take_1");
    assert_eq!(clips[0]["content"]["offset"], 0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_audio_track_fails_fast_on_unknown_bus_and_source() {
    ensure_catalog();
    let dir = scratch("bus");
    write_project(&dir, "project.json");

    let bad = carma(&dir, &["create", "audio-track", "--output", "bus-nope"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("no bus with id bus-nope"), "stderr: {err}");

    let bad = carma(&dir, &["create", "audio-track", "--source", "src-nope"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("no source with id src-nope"), "stderr: {err}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_audio_track_refuses_a_frameless_source() {
    ensure_catalog();
    let dir = scratch("noframes");
    let path = write_project(&dir, "project.json");
    let mut doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    doc["sources"] = serde_json::json!([{ "id": "src-x", "path": "media/a.wav" }]);
    std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let bad = carma(&dir, &["create", "audio-track", "--source", "src-x"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(
        err.contains("src-x has no frames"),
        "a playable clip needs its length: stderr: {err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// --- record --track <audio-id> end to end ---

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

fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

fn run_send(dir: &Path, runtime: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .arg("send")
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "send {args:?} must exit 0: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

#[test]
fn send_record_track_audio_appends_the_take_clip_at_stop() {
    ensure_catalog();
    let dir = scratch("e2e");
    let runtime = scratch("e2ert");
    let path = write_project(&dir, "project.json");
    let out = carma(&dir, &["create", "audio-track"]);
    assert!(out.status.success(), "{:?}", out);
    let track_id = String::from_utf8_lossy(&out.stdout).trim().to_string();

    let socket = socket_path(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if socket.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(100)); // daemon settles on the project

    // `--input-port` names the capture port explicitly; `--track` an audio
    // id records the normal audio take.
    let rec = run_send(
        &dir,
        &runtime,
        &["record", "--input-port", "in-1", "--track", &track_id],
    );
    assert!(rec["out"].as_str().unwrap().contains("media/"), "{rec}");

    // Let the fake worker capture real frames, then stop.
    std::thread::sleep(Duration::from_millis(200));
    let stop = run_send(&dir, &runtime, &["stop"]);
    let frames = stop["written_frames"].as_u64().unwrap();
    assert!(frames > 0, "take must have captured frames: {stop}");

    Command::new("kill")
        .args(["-INT", &daemon.id().to_string()])
        .status()
        .unwrap();
    let _ = daemon.wait();

    // The stop registered the WAV as a source AND appended the take's clip to
    // the named track at position 0 (no pre-roll) with the recorded length.
    let text = std::fs::read_to_string(&path).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let sources = doc["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 1, "the take registers its source: {text}");
    let track = doc["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == track_id)
        .unwrap();
    let clips = track["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1, "the take appends its clip: {text}");
    assert_eq!(clips[0]["position"]["audio"], 0, "no pre-roll: position 0");
    assert_eq!(
        clips[0]["length"]["audio"],
        frames * 5880,
        "clip length = recorded frames in ticks"
    );
    assert_eq!(
        clips[0]["content"]["source"], sources[0]["id"],
        "the clip references the registered take source"
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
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
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mon":{"device_key":"fake-monitor","device":"system: Fake Speakers (monitor)","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "audio_track";
