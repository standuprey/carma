//! Command-boundary scenarios for live document application from the CLI:
//! `carma config set` still writes `project.json`, and when a daemon is
//! running also sends a `config <key>` notify that the daemon acks as
//! eligible (whitelisted key) or as staged (non-whitelisted); every ack is a
//! readable broadcast event. `carma send reload` forces a full re-read onto a
//! running engine. Reaching no daemon is never an error: the file was still
//! written.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Unique scratch directory for one run.
fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_cfgn_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal project with a tempo entry and no ports.
fn write_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "cfg notify",
  "ports": { "inputs": [], "outputs": [] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120.0 } ]
}"#,
    )
    .unwrap();
}

/// Starts `carma daemon -c project.json` in `dir` with the given runtime dir.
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

/// Runs `carma` with args in `dir` and an explicit runtime dir.
fn carma(dir: &Path, runtime: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run")
}

/// The socket path the daemon computes for a scratch project.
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

/// Reads the value currently at a dot+index path via `carma config get`.
fn get_value(dir: &Path, runtime: &Path, path: &str) -> serde_json::Value {
    let out = carma(dir, runtime, &["config", "get", path]);
    assert!(
        out.status.success(),
        "config get must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

/// A control connection subscribed to `config`/`reload` events: reads the
/// subscribe ack, then any matching event the daemon broadcasts.
fn subscriber(socket: &Path) -> (UnixStream, BufReader<UnixStream>) {
    let mut stream = UnixStream::connect(socket).expect("connect to control socket");
    writeln!(
        stream,
        r#"{{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["config","reload"]}}"#
    )
    .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert!(ack.contains(r#""type":"ok""#), "subscribe ack: {ack}");
    (stream, reader)
}

#[test]
fn config_set_with_a_daemon_writes_the_file_and_broadcasts_a_notify() {
    ensure_catalog();
    let dir = scratch("notify");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let (mut _conn, mut reader) = subscriber(&socket);

    // The CLI writes the file then sends the notify; status stays clean.
    let out = carma(&dir, &runtime, &["config", "set", "tempo[0].bpm", "132"]);
    assert!(
        out.status.success(),
        "config set must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        get_value(&dir, &runtime, "tempo[0].bpm").as_f64(),
        Some(132.0)
    );

    // The daemon broadcasts the config event, and status reports a clean idle
    // snapshot (the file write is the only change).
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let event: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(event["type"], "config");
    assert_eq!(event["key"], "tempo[0].bpm");
    assert_eq!(
        event["effect"], "eligible",
        "whitelisted key is live-eligible: {event}"
    );

    let status = carma(&dir, &runtime, &["status"]);
    assert!(status.status.success());
    let snap: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&status.stdout).trim()).unwrap();
    assert_eq!(snap["state"], "idle");
    assert_eq!(snap["position"], 0);

    kill_int(&mut child);
    wait_exit(&mut child);
}

#[test]
fn config_set_without_a_daemon_writes_the_file_and_returns_no_error() {
    ensure_catalog();
    let dir = scratch("nodmn");
    write_project(&dir);
    let runtime = dir.join("runtime");

    let out = carma(&dir, &runtime, &["config", "set", "tempo[0].bpm", "120"]);
    assert!(
        out.status.success(),
        "config set without a daemon must still exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        get_value(&dir, &runtime, "tempo[0].bpm").as_f64(),
        Some(120.0)
    );
}

#[test]
fn non_whitelisted_config_key_is_acked_staged_without_live_apply() {
    ensure_catalog();
    let dir = scratch("staged");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let (mut _conn, mut reader) = subscriber(&socket);

    // `folder` is a top-level segment outside the live-apply whitelist.
    let out = carma(&dir, &runtime, &["config", "set", "folder", "test"]);
    assert!(out.status.success(), "staged ack is not an error");

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let event: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(event["type"], "config");
    assert_eq!(event["key"], "folder");
    assert_eq!(
        event["effect"], "staged",
        "non-whitelisted key is staged: {event}"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
}

#[test]
fn send_reload_returns_success_and_reads_the_document() {
    ensure_catalog();
    let dir = scratch("reload");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let (mut _conn, mut reader) = subscriber(&socket);

    let out = carma(&dir, &runtime, &["send", "reload"]);
    assert!(
        out.status.success(),
        "send reload must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
    assert_eq!(result["reloaded"], true, "reload result: {result}");

    // The daemon broadcasts the reload ack.
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let event: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(event["type"], "reload");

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
const LABEL: &str = "config_notify";
