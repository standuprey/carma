//! End-to-end live tempo/meter apply: with a daemon running a
//! metronome take under `CARMA_CAPTURE=fake`, `carma config set tempo[0].bpm`
//! writes the file and re-grids the take's click line live — the notify is
//! accepted and the session position keeps running with no jump or restart.
//! The audible re-grid itself is asserted at the engine/metronome level (the
//! in-process fake sink); here the command boundary verifies the wiring: the
//! change is applied (no error), `reload` is accepted, and the take's
//! position is continuous across the change.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_tempo_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A metronome-enabled project with an input, an output and tempo/meter.
fn write_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "tempo live",
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "metronome": {
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": { "frequency_hz": 880, "gain": 0.8 },
    "other_beats": { "frequency_hz": 440, "gain": 0.6 },
    "output": { "port": "out-main" }
  },
  "tempo": [ { "bpm": 120.0 } ],
  "meter": [ { "numerator": 4 } ]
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

fn carma(dir: &Path, runtime: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run")
}

fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

fn kill_int(child: &mut Child) {
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill -INT must run");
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

/// A connection subscribed to `position` (broadcast at ~20 Hz while a take
/// runs). Returns the stream and a reader with a read timeout.
fn position_subscriber(socket: &Path) -> (UnixStream, BufReader<UnixStream>) {
    let mut stream = UnixStream::connect(socket).expect("connect to control socket");
    writeln!(
        stream,
        r#"{{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["position"]}}"#
    )
    .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(400)))
        .unwrap();
    let mut _ack = String::new();
    let _ = reader.read_line(&mut _ack);
    (stream, reader)
}

/// Reads the next `position` event's frame count (skipping any other line).
fn next_position(reader: &mut BufReader<UnixStream>) -> Option<u64> {
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {
                let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                if v["type"] == "position" {
                    return v["frames"].as_u64();
                }
            }
            Err(_) => return None,
        }
    }
}

#[test]
fn mid_take_tempo_change_applies_and_position_keeps_running() {
    ensure_catalog();
    let dir = scratch("live");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let (mut _conn, mut reader) = position_subscriber(&socket);

    // Start a metronome take through the daemon.
    let out = carma(&dir, &runtime, &["send", "record"]);
    assert!(
        out.status.success(),
        "send record: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Position events flow and grow.
    let p1 = next_position(&mut reader).expect("position event");
    std::thread::sleep(Duration::from_millis(60));
    let p2 = next_position(&mut reader).expect("position event");
    std::thread::sleep(Duration::from_millis(60));
    let p3 = next_position(&mut reader).expect("position event");
    assert!(
        p1 <= p2 && p2 <= p3,
        "position must grow: {p1} <= {p2} <= {p3}"
    );

    // Live tempo change mid-take: writes the file, accepted by the daemon.
    let out = carma(&dir, &runtime, &["config", "set", "tempo[0].bpm", "100"]);
    assert!(
        out.status.success(),
        "config set mid-take: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val = carma(&dir, &runtime, &["config", "get", "tempo[0].bpm"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(String::from_utf8_lossy(&val.stdout).trim())
            .unwrap()
            .as_f64(),
        Some(100.0)
    );

    // The session keeps running: subsequent position events still grow and
    // never restart below the pre-change position.
    let q1 = next_position(&mut reader).expect("position after change");
    std::thread::sleep(Duration::from_millis(60));
    let q2 = next_position(&mut reader).expect("position after change");
    assert!(q1 <= q2, "position must stay monotonic: {q1} <= {q2}");
    assert!(
        q2 >= p3,
        "position must not restart or jump back after the change: {q2} < {p3}"
    );

    // reload is accepted live and the take still stops cleanly.
    let out = carma(&dir, &runtime, &["send", "reload"]);
    assert!(
        out.status.success(),
        "send reload mid-take: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        out.status.success(),
        "send stop: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    kill_int(&mut child);
    wait_exit(&mut child);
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
const LABEL: &str = "tempo_live_apply";
