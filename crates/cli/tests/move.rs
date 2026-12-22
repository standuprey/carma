//! Command-boundary scenarios for `carma send move <pos>`: the one-shot idle
//! playhead the next `send play` starts from, the live jump of a running
//! playback session, the refusal while a take records, and the missing /
//! unparsable-position errors. Every scenario runs `carma` as a subprocess
//! with `CARMA_CAPTURE=fake`, so no PipeWire device or daemon is needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_move_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal project with 480 bpm in 4/4 (6000-frame beats, 24000-frame bars)
/// and a capture input: musical positions resolve fast and exactly, and
/// `send record` plans against the same document.
fn write_move_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "move test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "ports": {
    "inputs": [
      { "alias": "in-stereo" }
    ],
    "outputs": [
      { "alias": "out-main" }
    ]
  },
  "metronome": { "enabled": false },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 480.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ]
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

/// Waits until `status` is in `state` and reports a position matching `pred`,
/// or panics after a bounded time.
fn wait_position(dir: &Path, runtime: &Path, pred: impl Fn(u64) -> bool) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let p = status_value(dir, runtime)["position"].as_u64().unwrap();
        if pred(p) {
            return p;
        }
        assert!(
            Instant::now() < deadline,
            "position never matched, last saw {p}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn send_play_starts_from_an_idle_move_and_respects_playback_start_after() {
    ensure_catalog();
    let dir = scratch("idle");
    write_move_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // Idle move to bar 3 beat 2: 2 whole 24000-frame bars + one 6000-frame
    // beat = frame 54000, reported as the position, state stays idle.
    let mv = carma(&dir, &runtime, &["send", "move", "3.2"]);
    assert!(
        mv.status.success(),
        "idle move must exit 0: {}",
        String::from_utf8_lossy(&mv.stderr)
    );
    let mv_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&mv.stdout).trim()).unwrap();
    assert_eq!(mv_json, serde_json::json!({"position": 54_000}));
    assert_eq!(status_value(&dir, &runtime)["state"], "idle");

    // The next play starts the session at that frame; position grows from it.
    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );
    assert_eq!(status_value(&dir, &runtime)["state"], "playing");
    let p1 = wait_position(&dir, &runtime, |p| p >= 54_000);
    std::thread::sleep(Duration::from_millis(100));
    let p2 = status_value(&dir, &runtime)["position"].as_u64().unwrap();
    assert!(
        p2 > p1,
        "position must grow past the moved frame: {p1} -> {p2}"
    );

    // Stop, then play again: playback.start (0) applies, the override is gone.
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    let play2 = carma(&dir, &runtime, &["send", "play"]);
    assert!(play2.status.success(), "{play2:?}");
    let restarted = wait_position(&dir, &runtime, |p| p < 5_000);
    assert!(
        restarted < 5_000,
        "later play must start near playback.start, got {restarted}"
    );

    carma(&dir, &runtime, &["send", "stop"]);
    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_move_while_playing_jumps_the_live_session() {
    ensure_catalog();
    let dir = scratch("live");
    write_move_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(play.status.success(), "{play:?}");
    wait_position(&dir, &runtime, |p| p > 1_000);

    // Jump to an absolute frame: position snaps there and keeps growing.
    let mv = carma(&dir, &runtime, &["send", "move", "100000"]);
    assert!(
        mv.status.success(),
        "live move must exit 0: {}",
        String::from_utf8_lossy(&mv.stderr)
    );
    let mv_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&mv.stdout).trim()).unwrap();
    assert_eq!(mv_json, serde_json::json!({"position": 100_000}));
    let p1 = wait_position(&dir, &runtime, |p| p >= 100_000);
    std::thread::sleep(Duration::from_millis(100));
    let p2 = status_value(&dir, &runtime)["position"].as_u64().unwrap();
    assert!(
        p2 > p1,
        "position must grow from the jumped frame: {p1} -> {p2}"
    );
    // The session is still the same playing session.
    assert_eq!(status_value(&dir, &runtime)["state"], "playing");

    carma(&dir, &runtime, &["send", "stop"]);
    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_move_is_refused_while_a_take_records() {
    ensure_catalog();
    let dir = scratch("recording");
    write_move_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "{rec:?}");
    let s = status_value(&dir, &runtime);
    assert_eq!(s["state"], "recording");

    let mv = carma(&dir, &runtime, &["send", "move", "1.1"]);
    assert!(!mv.status.success(), "move during a take must be refused");
    let err = String::from_utf8_lossy(&mv.stderr);
    assert!(
        err.contains("cannot move while recording"),
        "refusal must name the active take: {err}"
    );
    // Nothing changed: the take still records.
    assert_eq!(status_value(&dir, &runtime)["state"], "recording");

    carma(&dir, &runtime, &["send", "stop"]);
    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_move_with_missing_or_unparsable_positions_errors() {
    ensure_catalog();
    let dir = scratch("bad");
    write_move_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // No position: a CLI usage error before anything reaches the daemon.
    let none = carma(&dir, &runtime, &["send", "move"]);
    assert!(!none.status.success(), "move without a position must fail");
    assert!(
        String::from_utf8_lossy(&none.stderr).contains("move requires exactly one position"),
        "{}",
        String::from_utf8_lossy(&none.stderr)
    );

    // Unparsable positions are refused by the daemon with the parse failure.
    for (pos, needle) in [
        ("banana", "unparsable position: banana"),
        ("3.2.0", "subdiv"),
    ] {
        let out = carma(&dir, &runtime, &["send", "move", pos]);
        assert!(!out.status.success(), "move {pos} must fail");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(needle),
            "{pos}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(status_value(&dir, &runtime)["state"], "idle");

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
const LABEL: &str = "move";
