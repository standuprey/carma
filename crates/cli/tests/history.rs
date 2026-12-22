//! Command-boundary scenarios for `carma history`: list snapshots, restore,
//! undo/redo round-trips across invocations, redo invalidation on new writes,
//! unknown timestamps and the active-daemon stop/abort path. Every scenario
//! runs the real binary as a subprocess from a scratch project directory.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_histcli_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `carma` in `dir` with a private runtime directory (no real daemon).
fn carma(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .output()
        .expect("carma must run")
}

/// Runs a command expected to succeed and returns its trimmed stdout.
fn ok(dir: &Path, args: &[&str]) -> String {
    let out = carma(dir, args);
    assert!(
        out.status.success(),
        "carma {args:?} must exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn list(dir: &Path) -> Vec<String> {
    let out = ok(dir, &["history", "list"]);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("list must be JSON: {e}; got {out}"))
}

fn snapshot_file(dir: &Path, ts: &str) -> PathBuf {
    dir.join("history").join(format!("project_{ts}.json"))
}

/// A scratch project whose document has `name` set to `label`, `history.limit`
/// 100 and no trailing newline so byte comparisons are exact.
fn write_project(dir: &Path, name: &str) {
    std::fs::write(
        dir.join("project.json"),
        format!(r#"{{"name":"{name}","tempo":[{{"bpm":120}}],"history":{{"limit":100}}}}"#),
    )
    .unwrap();
}

/// Builds one project version by running `config set name <name>`.
fn set_name(dir: &Path, name: &str) -> Vec<u8> {
    ok(dir, &["config", "set", "name", name]);
    std::fs::read(dir.join("project.json")).unwrap()
}

/// Ages the persisted debounce marker past the 5 s window.
fn expire_debounce(dir: &Path) {
    let marker = dir.join("history").join(".last_archive");
    let last: i64 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::fs::write(marker, (last - 6).to_string()).unwrap();
}

fn spawn_daemon(dir: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["daemon"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .env("CARMA_CAPTURE", "fake")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("daemon must start")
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

fn stop_daemon(mut child: Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill -INT must run");
    assert!(status.success());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait().unwrap() {
            Some(status) => {
                assert!(status.success(), "daemon must exit cleanly: {status:?}");
                return;
            }
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            None => panic!("daemon did not exit in time"),
        }
    }
}

fn socket_path(dir: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    dir.join("runtime")
        .join("carma")
        .join(format!("{slug}.sock"))
}

#[derive(Clone, Copy)]
enum FakeReply {
    Ok(&'static str),
    Err(&'static str),
    Hang,
}

/// Binds a fake control socket that answers `status` and, when the status says
/// active, `stop`. Records received commands and the project bytes present at
/// the moment `stop` arrives.
fn fake_daemon(
    dir: &Path,
    status_state: &'static str,
    stop_reply: FakeReply,
    commands: Arc<Mutex<Vec<String>>>,
    bytes_at_stop: Arc<Mutex<Option<Vec<u8>>>>,
) -> std::thread::JoinHandle<()> {
    let socket = socket_path(dir);
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let project = dir.join("project.json");
    let expected = if status_state == "idle" { 1 } else { 2 };
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while commands.lock().unwrap().len() < expected && Instant::now() < deadline {
            match listener.accept() {
                Ok((stream, _)) => {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                    let id = req["id"].as_str().unwrap_or("").to_string();
                    let cmd = req["cmd"].as_str().unwrap_or("").to_string();
                    commands.lock().unwrap().push(cmd.clone());
                    let reply = match cmd.as_str() {
                        "status" => format!(
                            r#"{{"v":1,"type":"ok","id":"{id}","result":{{"state":"{status_state}","position":0,"take":null}}}}"#
                        ),
                        "stop" => {
                            *bytes_at_stop.lock().unwrap() =
                                Some(std::fs::read(&project).unwrap_or_default());
                            match stop_reply {
                                FakeReply::Ok(result) => format!(
                                    r#"{{"v":1,"type":"ok","id":"{id}","result":{result}}}"#
                                ),
                                FakeReply::Err(error) => format!(
                                    r#"{{"v":1,"type":"err","id":"{id}","error":"{error}"}}"#
                                ),
                                FakeReply::Hang => {
                                    // Keep the connection open past the CLI's
                                    // stop timeout without answering.
                                    std::thread::sleep(Duration::from_millis(2500));
                                    continue;
                                }
                            }
                        }
                        other => format!(
                            r#"{{"v":1,"type":"err","id":"{id}","error":"unexpected {other}"}}"#
                        ),
                    };
                    let mut stream = stream;
                    let _ = writeln!(stream, "{reply}");
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("fake daemon accept failed: {e}"),
            }
        }
    })
}

#[test]
fn list_prints_snapshots_as_an_ascending_json_array() {
    ensure_catalog();
    let dir = scratch("list");
    write_project(&dir, "S0");
    assert_eq!(ok(&dir, &["history", "list"]), "[]");

    let history = dir.join("history");
    std::fs::create_dir_all(&history).unwrap();
    std::fs::write(history.join("project_2020-01-02T00-00-00.json"), "b").unwrap();
    std::fs::write(history.join("project_2020-01-01T00-00-00.json"), "a").unwrap();
    std::fs::write(history.join("state.json"), "{}").unwrap();
    std::fs::write(history.join(".last_archive"), "0").unwrap();
    let out = ok(&dir, &["history", "list"]);
    let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        parsed,
        serde_json::json!(["2020-01-01T00-00-00", "2020-01-02T00-00-00"])
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn restore_undo_and_redo_round_trip_byte_identically_across_invocations() {
    ensure_catalog();
    let dir = scratch("roundtrip");
    write_project(&dir, "S0");
    let s0_bytes = std::fs::read(dir.join("project.json")).unwrap();
    let s1_bytes = set_name(&dir, "S1");
    let timestamps = list(&dir);
    assert_eq!(
        timestamps.len(),
        1,
        "first write archives S0: {timestamps:?}"
    );
    let s0_ts = timestamps[0].clone();
    assert_eq!(
        std::fs::read(snapshot_file(&dir, &s0_ts)).unwrap(),
        s0_bytes
    );

    assert_eq!(
        ok(&dir, &["history", "restore", &s0_ts]),
        format!("restored {s0_ts}")
    );
    assert_eq!(
        std::fs::read(dir.join("project.json")).unwrap(),
        s0_bytes,
        "restore writes the snapshot bytes verbatim"
    );
    let after_restore = list(&dir);
    assert_eq!(after_restore.len(), 2, "pre-restore S1 was flushed");
    let s1_ts = after_restore
        .iter()
        .find(|ts| **ts != s0_ts)
        .expect("flushed S1 snapshot")
        .clone();
    assert_eq!(
        std::fs::read(snapshot_file(&dir, &s1_ts)).unwrap(),
        s1_bytes
    );

    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s1_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s1_bytes);

    assert_eq!(ok(&dir, &["history", "redo"]), format!("restored {s0_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s0_bytes);

    // A second round-trip through separate invocations keeps working.
    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s1_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s1_bytes);
    assert_eq!(ok(&dir, &["history", "redo"]), format!("restored {s0_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s0_bytes);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn new_write_after_undo_deletes_the_redo_branch_and_redo_fails() {
    ensure_catalog();
    let dir = scratch("invalidate");
    write_project(&dir, "S0");
    set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();
    let restored = ok(&dir, &["history", "restore", &s0_ts]);
    assert_eq!(restored, format!("restored {s0_ts}"));
    let s1_ts = list(&dir)
        .into_iter()
        .find(|ts| *ts != s0_ts)
        .expect("S1 flushed");
    let s1_bytes = std::fs::read(snapshot_file(&dir, &s1_ts)).unwrap();

    // Undo makes S0 the redo target; a new write must delete it.
    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s1_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s1_bytes);
    expire_debounce(&dir);
    set_name(&dir, "S2");
    assert!(
        !snapshot_file(&dir, &s0_ts).exists(),
        "the redo-branch snapshot file must be deleted"
    );
    assert_eq!(
        list(&dir),
        vec![s1_ts.clone()],
        "only the pre-write snapshot remains"
    );
    let redo = carma(&dir, &["history", "redo"]);
    assert!(!redo.status.success(), "redo after a new write must fail");
    assert!(
        !String::from_utf8_lossy(&redo.stderr).is_empty(),
        "redo failure needs a clear message"
    );

    // The pre-write state S1 is the next undo target.
    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s1_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s1_bytes);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn new_write_after_normal_edits_pushes_the_pre_write_state_onto_undo() {
    ensure_catalog();
    let dir = scratch("normaledit");
    write_project(&dir, "S0");
    let s0_bytes = std::fs::read(dir.join("project.json")).unwrap();
    set_name(&dir, "S1");
    let s1_bytes = std::fs::read(dir.join("project.json")).unwrap();
    expire_debounce(&dir);
    set_name(&dir, "S2");
    let timestamps = list(&dir);
    assert_eq!(timestamps.len(), 2, "two bursts archive two snapshots");
    let s1_ts = timestamps[1].clone();
    assert_eq!(
        std::fs::read(snapshot_file(&dir, &s1_ts)).unwrap(),
        s1_bytes
    );

    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s1_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s1_bytes);
    let s0_ts = timestamps[0].clone();
    assert_eq!(ok(&dir, &["history", "undo"]), format!("restored {s0_ts}"));
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s0_bytes);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unknown_malformed_timestamps_and_empty_stacks_fail_cleanly() {
    ensure_catalog();
    let dir = scratch("errors");
    write_project(&dir, "S0");
    let before = std::fs::read(dir.join("project.json")).unwrap();
    let unknown = carma(&dir, &["history", "restore", "1999-01-01T00-00-00"]);
    assert!(!unknown.status.success());
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("1999-01-01T00-00-00"),
        "stderr must name the missing timestamp"
    );
    let malformed = carma(&dir, &["history", "restore", "not-a-timestamp"]);
    assert!(!malformed.status.success());
    assert!(std::fs::read(dir.join("project.json")).unwrap() == before);
    assert!(list(&dir).is_empty());

    for cmd in ["undo", "redo"] {
        let out = carma(&dir, &["history", cmd]);
        assert!(!out.status.success(), "empty {cmd} must fail");
        assert!(std::fs::read(dir.join("project.json")).unwrap() == before);
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn active_daemon_session_is_stopped_before_the_swap() {
    ensure_catalog();
    let dir = scratch("stopok");
    write_project(&dir, "S0");
    let s0_bytes = std::fs::read(dir.join("project.json")).unwrap();
    let s1_bytes = set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let bytes_at_stop = Arc::new(Mutex::new(None));
    let server = fake_daemon(
        &dir,
        "recording",
        FakeReply::Ok(r#"{"aborted":"count-off"}"#),
        Arc::clone(&commands),
        Arc::clone(&bytes_at_stop),
    );

    assert_eq!(
        ok(&dir, &["history", "restore", &s0_ts]),
        format!("restored {s0_ts}")
    );
    server.join().unwrap();
    assert_eq!(
        *commands.lock().unwrap(),
        vec!["status".to_string(), "stop".to_string()]
    );
    assert_eq!(
        bytes_at_stop.lock().unwrap().as_deref(),
        Some(s1_bytes.as_slice()),
        "the swap must happen only after stop returns"
    );
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s0_bytes);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn idle_daemon_proceeds_without_sending_stop() {
    ensure_catalog();
    let dir = scratch("idle");
    write_project(&dir, "S0");
    set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let bytes_at_stop = Arc::new(Mutex::new(None));
    let server = fake_daemon(
        &dir,
        "idle",
        FakeReply::Ok("{}"),
        Arc::clone(&commands),
        Arc::clone(&bytes_at_stop),
    );
    assert_eq!(
        ok(&dir, &["history", "restore", &s0_ts]),
        format!("restored {s0_ts}")
    );
    server.join().unwrap();
    assert_eq!(*commands.lock().unwrap(), vec!["status".to_string()]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn failed_stop_aborts_without_touching_project_json() {
    ensure_catalog();
    let dir = scratch("stopfail");
    write_project(&dir, "S0");
    set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();
    let before = std::fs::read(dir.join("project.json")).unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let bytes_at_stop = Arc::new(Mutex::new(None));
    let server = fake_daemon(
        &dir,
        "playing",
        FakeReply::Err("stop failed"),
        Arc::clone(&commands),
        Arc::clone(&bytes_at_stop),
    );

    let out = carma(&dir, &["history", "restore", &s0_ts]);
    assert!(!out.status.success(), "a failed stop must abort the swap");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("stop failed") || stderr.contains("stop"),
        "stderr must explain the failed stop: {stderr}"
    );
    server.join().unwrap();
    assert_eq!(
        *commands.lock().unwrap(),
        vec!["status".to_string(), "stop".to_string()]
    );
    assert_eq!(
        std::fs::read(dir.join("project.json")).unwrap(),
        before,
        "project.json must stay byte-identical after an aborted stop"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn timed_out_stop_aborts_without_touching_project_json() {
    ensure_catalog();
    let dir = scratch("stop_timeout");
    write_project(&dir, "S0");
    set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();
    let before = std::fs::read(dir.join("project.json")).unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let bytes_at_stop = Arc::new(Mutex::new(None));
    let server = fake_daemon(
        &dir,
        "recording",
        FakeReply::Hang,
        Arc::clone(&commands),
        Arc::clone(&bytes_at_stop),
    );

    let out = carma(&dir, &["history", "restore", &s0_ts]);
    assert!(
        !out.status.success(),
        "a timed-out stop must abort the swap"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("history restore failed"),
        "stderr must explain the failed stop: {stderr}"
    );
    server.join().unwrap();
    assert_eq!(
        *commands.lock().unwrap(),
        vec!["status".to_string(), "stop".to_string()]
    );
    assert_eq!(
        std::fs::read(dir.join("project.json")).unwrap(),
        before,
        "project.json must stay byte-identical after a timed-out stop"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn real_fake_capture_daemon_recording_is_stopped_before_restore() {
    ensure_catalog();
    let dir = scratch("realdmn");
    let project = r#"{"name":"S0","ports":{"inputs":[{ "alias": "in-1" }],"outputs":[]},"metronome":{"enabled":false},"tempo":[{"at":{"beats":0},"bpm":120}],"meter":[{"at":{"beats":0},"numerator":4,"denominator":4}],"history":{"limit":100}}"#;
    std::fs::write(dir.join("project.json"), project).unwrap();
    let s0_bytes = std::fs::read(dir.join("project.json")).unwrap();
    set_name(&dir, "S1");
    let s0_ts = list(&dir)[0].clone();

    let daemon = spawn_daemon(&dir);
    wait_for_socket(&socket_path(&dir));
    let _ = ok(&dir, &["send", "record"]);
    let before = ok(&dir, &["status"]);
    let before: serde_json::Value = serde_json::from_str(&before).unwrap();
    assert_eq!(
        before["state"], "recording",
        "take must be active: {before}"
    );
    let before_swap = std::fs::read(dir.join("project.json")).unwrap();

    assert_eq!(
        ok(&dir, &["history", "restore", &s0_ts]),
        format!("restored {s0_ts}")
    );
    let status = ok(&dir, &["status"]);
    let status: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(status["state"], "idle", "restore must stop the take");
    assert_eq!(std::fs::read(dir.join("project.json")).unwrap(), s0_bytes);
    assert_ne!(s0_bytes, before_swap);
    stop_daemon(daemon);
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
const LABEL: &str = "history";
