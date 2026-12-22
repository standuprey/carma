//! Command-boundary scenarios for the notes-only take: `carma send record
//! --track <id>` starts it, `carma send note on|off <pitch> [<velocity>]`
//! pushes timed input into it (the off echoes the gate), and `carma send
//! stop` merges the episode into one clip on the target track. Every scenario
//! runs the real `carma` binary and daemon as subprocesses with
//! `CARMA_CAPTURE=fake`, so no PipeWire device is needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_note_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project with one midi track (`trk-m`) routed through a Master bus, plus
/// the shared surface a daemon needs to start (ports, tempo/meter).
fn write_midi_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "sources": [],
  "tracks": [
    { "id": "trk-m", "name": "Keys", "type": "midi",
      "channel": { "gain": { "value": 1.0 }, "pan": { "value": 0.0 }, "mute": { "value": false },
                   "output": { "bus": "bus-master" } },
      "clips": [] }
  ],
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
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => panic!("daemon did not exit"),
            Err(e) => panic!("daemon wait failed: {e}"),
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
        "send {args:?} must exit 0: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

/// Runs `carma <args...>`, asserting a non-zero exit and returning stderr.
fn expect_fail(dir: &Path, runtime: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("CARMA_CAPTURE", "fake")
        .output()
        .expect("carma must run");
    assert!(
        !out.status.success(),
        "{args:?} must fail: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn a_notes_take_records_pushed_notes_and_merges_them_at_stop() {
    ensure_catalog();
    let dir = scratch("ok");
    let runtime = scratch("rt");
    write_midi_project(&dir);
    let socket = socket_path(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);
    std::thread::sleep(Duration::from_millis(100)); // daemon settles on the project

    let rec = send(&dir, &runtime, &["record", "--track", "trk-m"]);
    assert_eq!(rec["track"], serde_json::json!("trk-m"));

    // Note-on echoes the pitch; the note-off echoes the off − on gate.
    let on = send(&dir, &runtime, &["note", "on", "60", "100"]);
    assert_eq!(on["pitch"], serde_json::json!(60));
    std::thread::sleep(Duration::from_millis(30));
    let off = send(&dir, &runtime, &["note", "off", "60"]);
    assert_eq!(off["pitch"], serde_json::json!(60));
    assert!(
        off["gate"].as_u64().unwrap() > 0,
        "the gate must be the off − on frame span: {off}"
    );

    // A second pair lands in the same episode.
    send(&dir, &runtime, &["note", "on", "64", "90"]);
    std::thread::sleep(Duration::from_millis(30));
    let off2 = send(&dir, &runtime, &["note", "off", "64"]);
    assert!(off2["gate"].as_u64().unwrap() > 0);

    // Status shows the notes-only take with its episode size.
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(status["take"]["track"], serde_json::json!("trk-m"));
    assert_eq!(status["take"]["notes"], serde_json::json!(2));

    // Stop merges one clip holding the two notes; nothing else changed.
    let stop = send(&dir, &runtime, &["stop"]);
    assert_eq!(stop["notes"], serde_json::json!(2));

    kill_int(&mut daemon);
    wait_exit(&mut daemon);

    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let track = doc["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "trk-m")
        .unwrap();
    let clips = track["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1, "the take must merge into one clip: {text}");
    let notes = clips[0]["content"]["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["pitch"], 60);
    assert_eq!(notes[0]["velocity"], 100);
    assert!(notes[0]["gate"]["beats"].as_f64().unwrap() > 0.0);
    assert_eq!(notes[1]["pitch"], 64);
    assert_eq!(notes[1]["velocity"], 90);
    // The source list stays empty: a notes-only take writes no WAV.
    assert!(
        doc["sources"].as_array().unwrap().is_empty(),
        "no take source may be registered: {text}"
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
}

#[test]
fn note_and_record_track_refuse_usage_errors_and_an_idle_daemon() {
    ensure_catalog();
    let dir = scratch("refuse");
    let runtime = scratch("rt2");
    write_midi_project(&dir);
    let socket = socket_path(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);
    std::thread::sleep(Duration::from_millis(100));

    // `-p` alongside a midi `--track` target: the CLI forwards both and the
    // daemon refuses — a notes-only take has no capture port.
    let err = expect_fail(
        &dir,
        &runtime,
        &["send", "record", "-p", "in-1", "--track", "trk-m"],
    );
    assert!(err.contains("mutually exclusive"), "stderr: {err}");

    // A note-off while idle is refused by the daemon with a reason.
    let err = expect_fail(&dir, &runtime, &["send", "note", "off", "60"]);
    assert!(err.contains("no midi take recording"), "stderr: {err}");

    // A malformed note command is a usage error before the socket is touched.
    let err = expect_fail(&dir, &runtime, &["send", "note", "on", "60"]);
    assert!(err.contains("velocity"), "stderr: {err}");
    let err = expect_fail(&dir, &runtime, &["send", "note", "on", "200", "100"]);
    assert!(err.contains("pitch"), "stderr: {err}");

    kill_int(&mut daemon);
    wait_exit(&mut daemon);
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
const LABEL: &str = "note_take";
