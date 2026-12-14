//! Command-boundary scenarios for live automation capture: `carma send record
//! --automation-only` starts a capture take that accepts `carma send autom`
//! and leaves no WAV when stopped. Every scenario runs the real `carma` binary
//! and daemon as subprocesses with `CARMA_CAPTURE=fake`, so no PipeWire device
//! is needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_autom_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project with a `trk-1` track and `bus-master` bus (so `autom` targets
/// validate) and a 120 bpm tempo map (so arrival frames convert to beats).
fn write_autom_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "id": "in-1", "name": "Fake Input 1", "hardware_channels": [1, 2] } ],
    "outputs": [ { "id": "out-main", "name": "Fake Headphones", "hardware_channels": [1, 2] } ]
  },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [],
  "tracks": [ { "id": "trk-1", "channel": { "output": { "bus": "bus-master" } }, "clips": [] } ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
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

/// Runs `carma send <args...>` from `dir`, asserting exit 0 and returning the
/// printed `result` JSON of the `ok` response.
fn send(dir: &Path, runtime: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .arg("send")
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "send {args:?} must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

#[test]
fn automation_only_capture_accepts_send_autom_and_stops_without_a_wav() {
    let dir = scratch("capture");
    let runtime = scratch("runtime");
    write_autom_project(&dir);

    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket_path(&dir, &runtime));

    let rec = send(&dir, &runtime, &["record", "--automation-only"]);
    assert_eq!(rec["automation_only"], serde_json::json!(true));
    std::thread::sleep(Duration::from_millis(30));

    let ack = send(&dir, &runtime, &["autom", "tracks.trk-1.gain", "0.7"]);
    assert_eq!(ack["target"], serde_json::json!("tracks.trk-1.gain"));
    assert_eq!(ack["value"], serde_json::json!(0.7));
    assert!(ack["beat"].as_f64().unwrap() >= 0.0);

    let stop = send(&dir, &runtime, &["stop"]);
    assert_eq!(stop["automation_only"], serde_json::json!(true));

    // No WAV is written by an automation-only take.
    let media = dir.join("media");
    let wav_count = if media.exists() {
        std::fs::read_dir(&media)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("wav"))
            .count()
    } else {
        0
    };
    assert_eq!(wav_count, 0, "automation-only must leave no WAV");

    kill_int(&mut daemon);
    wait_exit(&mut daemon);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&runtime);
}
