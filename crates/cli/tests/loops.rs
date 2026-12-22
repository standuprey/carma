//! Command-boundary scenarios for loop regions (`playback.loops`) on
//! `carma send play` sessions: a `"forever"` section cycles the reported
//! position inside its range, an integer repeat count plays its passes then
//! grows past the section end, a disabled region never wraps, and a
//! malformed enabled region fails the plan fast. Every scenario runs `carma`
//! as a subprocess with `CARMA_CAPTURE=fake`, so no PipeWire device or
//! daemon is needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_loops_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 48k stereo 24-bit WAV fixture of constant amplitude `value`.
fn write_wav24_stereo(path: &Path, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body_len = frames * 2 * 3;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48000u32.to_le_bytes());
    bytes.extend_from_slice(&(48000u32 * 2 * 3).to_le_bytes());
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    let scaled = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
    for _ in 0..frames * 2 {
        bytes.extend_from_slice(&scaled.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

/// The canonical clip project plus a `playback.loops[]` array (`loops_json`
/// interpolated verbatim), `out-main` → "Fake Headphones".
fn write_clip_project(dir: &Path, loops_json: &str) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "format": "carma.project",
  "version": {{ "major": 1, "minor": 0 }},
  "name": "loop test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "ports": {{
    "outputs": [
      {{ "alias": "out-main" }}
    ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Clip",
      "channel": {{ "gain": {{ "id": "g-1", "value": 0.8 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 0 }},
          "length": {{ "audio": 282240000 }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {loops_json} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#
        ),
    )
    .unwrap();
}

/// One `playback.loops[]` entry in ticks (5880 ticks = 1 frame).
fn loop_entry(start_frames: u64, end_frames: u64, count: &str, enabled: bool) -> String {
    format!(
        "{{ \"id\": \"loop-1\", \"start\": {{ \"audio\": {} }}, \"end\": {{ \"audio\": {} }}, \"repeat_count\": \"{count}\", \"enabled\": {enabled} }}",
        start_frames * 5880,
        end_frames * 5880
    )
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

fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

fn carma(dir: &Path, runtime: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run")
}

fn status_value(dir: &Path, runtime: &Path) -> serde_json::Value {
    let out = carma(dir, runtime, &["status"]);
    assert!(
        out.status.success(),
        "status must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

#[test]
fn forever_loop_keeps_the_reported_position_inside_the_region() {
    ensure_catalog();
    let dir = scratch("forever");
    write_wav24_stereo(&dir.join("media/tone.wav"), 60_000, 0.25);
    // Region [0, 24000) (0.5 s), forever.
    write_clip_project(&dir, &loop_entry(0, 24_000, "forever", true));
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );

    // Several reads across ~0.8 s: the position cycles inside the section and
    // never reaches its end (a wall-clock ~0.8 s session would otherwise
    // reach ~38400 frames).
    let mut saw_growth = false;
    let mut prev = 0u64;
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(100));
        let s = status_value(&dir, &runtime);
        assert_eq!(s["state"], "playing");
        let p = s["position"].as_u64().expect("position is a frame count");
        assert!(p < 24_000, "position must stay inside the loop: {p}");
        if p > prev {
            saw_growth = true;
        }
        prev = p;
    }
    assert!(saw_growth, "the position must advance within the loop");

    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn disabled_loop_never_wraps_the_position() {
    ensure_catalog();
    let dir = scratch("disabled");
    write_wav24_stereo(&dir.join("media/tone.wav"), 60_000, 0.25);
    // Region [0, 24000) but disabled: the walk ignores it and position grows.
    write_clip_project(&dir, &loop_entry(0, 24_000, "forever", false));
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );

    // Past the would-be wrap point (0.5 s): the position must have grown
    // beyond the region end.
    std::thread::sleep(Duration::from_millis(800));
    let s = status_value(&dir, &runtime);
    assert_eq!(s["state"], "playing");
    let p = s["position"].as_u64().expect("position is a frame count");
    assert!(
        p > 24_000,
        "a disabled loop must not wrap the walk, position {p}"
    );

    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn integer_repeat_count_section_continues_past_its_end_after_the_count() {
    ensure_catalog();
    let dir = scratch("count");
    write_wav24_stereo(&dir.join("media/tone.wav"), 60_000, 0.25);
    // Region [0, 2400) (0.05 s) for 3 total passes; the walk must leave the
    // section after ~0.15 s and keep growing linearly.
    write_clip_project(&dir, &loop_entry(0, 2400, "3", true));
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );

    // Let all 3 passes finish (3 × 0.05 s) plus slack before stopping.
    std::thread::sleep(Duration::from_millis(600));
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        stop.status.success(),
        "send stop must exit 0: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let stop_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&stop.stdout).trim()).unwrap();
    let position = stop_json["position"]
        .as_u64()
        .expect("stop reports a position");
    assert!(
        position > 2400,
        "after 3 passes the walk must continue past the section, got {position}"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn malformed_enabled_loop_fails_the_plan_fast() {
    ensure_catalog();
    let dir = scratch("malformed");
    write_wav24_stereo(&dir.join("media/tone.wav"), 60_000, 0.25);
    // An enabled region with an unusable repeat count must fail planning.
    write_clip_project(&dir, &loop_entry(0, 24_000, "0", true));
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(!out.status.success(), "a malformed enabled loop must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("repeat_count"),
        "must name the repeat_count rule: {stderr}"
    );
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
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
const LABEL: &str = "loops";
