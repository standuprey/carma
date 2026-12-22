//! Command-boundary scenarios for live automation during playback:
//! `carma send play` accepts `carma send autom` and applies it to the running
//! mix; an unarmed session discards the moves at stop, an armed session
//! (`--arm-automation`) merges them into project.json. Every scenario runs the
//! real `carma` binary and daemon as subprocesses with `CARMA_CAPTURE=fake`,
//! so no PipeWire device is needed.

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
/// validate) and a 120 bpm tempo map (so arrival frames convert to beats),
/// with no clips — a zero-line playback session is legal and silent, and the
/// merge below only needs the grid and the targets.
fn write_autom_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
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

/// A daemon-side `send autom` two-move pass, with wall-clock gaps so the
/// session clock spreads the beats (a same-beat pair would collapse).
fn pass(dir: &Path, runtime: &Path, arm: bool) {
    let play = if arm {
        send(dir, runtime, &["play", "--arm-automation"])
    } else {
        send(dir, runtime, &["play"])
    };
    assert_eq!(
        play["lines"],
        serde_json::json!(0),
        "clipless project plans zero lines"
    );

    let a1 = send(dir, runtime, &["autom", "tracks.trk-1.gain", "0.7"]);
    assert_eq!(a1["target"], serde_json::json!("tracks.trk-1.gain"));
    assert_eq!(a1["value"], serde_json::json!(0.7));
    assert!(a1["beat"].as_f64().unwrap() >= 0.0);
    std::thread::sleep(Duration::from_millis(40));

    let a2 = send(dir, runtime, &["autom", "tracks.trk-1.gain", "0.8"]);
    assert_eq!(a2["value"], serde_json::json!(0.8));
    std::thread::sleep(Duration::from_millis(40));

    send(dir, runtime, &["stop"]);
}

#[test]
fn armed_play_captures_automation_and_merges_at_stop() {
    ensure_catalog();
    let dir = scratch("armed");
    let runtime = scratch("runtime");
    write_autom_project(&dir);

    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket_path(&dir, &runtime));

    pass(&dir, &runtime, true);

    // The armed stop merged the performed moves into the document.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    assert!(
        doc.contains("automation"),
        "armed stop must write automation"
    );
    assert!(
        doc.contains("0.8"),
        "the second move must survive the merge: {doc}"
    );

    // No WAV is written by a capture pass over playback.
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
    assert_eq!(wav_count, 0, "an armed playback pass must leave no WAV");

    kill_int(&mut daemon);
    wait_exit(&mut daemon);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&runtime);
}

#[test]
fn unarmed_play_auditions_automation_and_discards_it() {
    ensure_catalog();
    let dir = scratch("unarmed");
    let runtime = scratch("runtime2");
    write_autom_project(&dir);

    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket_path(&dir, &runtime));

    pass(&dir, &runtime, false);

    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    assert!(
        !doc.contains("automation"),
        "an unarmed stop must not write automation"
    );

    kill_int(&mut daemon);
    wait_exit(&mut daemon);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&runtime);
}

#[test]
fn autom_is_refused_during_a_recording_take() {
    ensure_catalog();
    // Takes never capture automation: `send autom` while a take records is a
    // hard refusal pointing at the armed playback pass. Nothing is merged at
    // stop, so the document stays automation-free.
    let dir = scratch("refuse-take");
    let runtime = scratch("runtime-refuse");
    write_autom_project(&dir);

    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket_path(&dir, &runtime));

    let rec = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", "record"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .output()
        .expect("carma must run");
    assert!(
        rec.status.success(),
        "record must start a take: {}",
        String::from_utf8_lossy(&rec.stdout)
    );

    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", "autom", "tracks.trk-1.gain", "0.5"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .output()
        .expect("carma must run");
    assert!(
        !out.status.success(),
        "send autom during a take must be refused"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--arm-automation"),
        "refusal must point at the armed pass, got {err}"
    );

    let stop = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", "stop"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .output()
        .expect("carma must run");
    assert!(stop.status.success(), "stop must succeed");

    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    assert!(
        !doc.contains("automation"),
        "a take must not write automation"
    );

    kill_int(&mut daemon);
    wait_exit(&mut daemon);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&runtime);
}

#[test]
fn automation_only_record_flag_is_retired() {
    ensure_catalog();
    // The record flag the replaced capture path exposed must be refused: the
    // capture niche moved to armed playback.
    let dir = scratch("retired");
    write_autom_project(&dir);
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .arg("send")
        .arg("record")
        .arg("--automation-only")
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(
        !out.status.success(),
        "--automation-only must be rejected: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let _ = std::fs::remove_dir_all(&dir);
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
const LABEL: &str = "autom";
