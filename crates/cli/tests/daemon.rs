//! Command-boundary scenarios for the daemon surface: `carma daemon` binds a
//! control socket and answers JSONL `status` requests; `carma status` and
//! `carma send status` print the same snapshot and fail fast without a
//! daemon; a second daemon is refused; stale sockets are rebound; SIGINT
//! removes the socket. Each scenario runs `carma` as a subprocess with its
//! own scratch project and runtime dir, so no real runtime directory is
//! touched.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Unique scratch directory for one run.
fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_daemon_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal valid project file; the daemon validates it at start.
fn write_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "daemon test",
  "ports": { "inputs": [], "outputs": [] }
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
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma daemon must start")
}

/// Waits until `path` exists (the daemon bound its socket), or fails.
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

/// One raw JSONL round trip on the control socket.
fn raw_request(socket: &Path, line: &str) -> String {
    let mut stream = UnixStream::connect(socket).expect("connect to control socket");
    writeln!(stream, "{line}").unwrap();
    let mut response = String::new();
    BufReader::new(stream)
        .read_line(&mut response)
        .expect("read response line");
    response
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

/// The socket path the daemon computes for a scratch project: the project's
/// parent folder name under `<runtime>/carma/`.
fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

#[test]
fn daemon_binds_socket_and_answers_status_with_id_echo() {
    let dir = scratch("bind");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let response = raw_request(
        &socket,
        r#"{"v":1,"id":"abc","type":"request","cmd":"status"}"#,
    );
    let env: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(env["v"], 1);
    assert_eq!(env["type"], "ok");
    assert_eq!(env["id"], "abc");
    assert_eq!(
        env["result"],
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    // Unknown commands answer err, echoing the id.
    let response = raw_request(
        &socket,
        r#"{"v":1,"id":"xyz","type":"request","cmd":"bogus"}"#,
    );
    let env: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(env["type"], "err");
    assert_eq!(env["id"], "xyz");
    assert_eq!(env["error"], "unknown command: bogus");

    kill_int(&mut child);
    wait_exit(&mut child);
    assert!(!socket.exists(), "SIGINT must remove the socket");
}

#[test]
fn carma_status_and_send_status_print_the_same_snapshot() {
    let dir = scratch("status");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let expected: serde_json::Value =
        serde_json::from_str(r#"{"state":"idle","position":0,"take":null}"#).unwrap();
    for args in [&["status"][..], &["send", "status"][..]] {
        let out = carma(&dir, &runtime, args);
        assert!(out.status.success(), "{args:?} must exit 0");
        let value: serde_json::Value =
            serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
        assert_eq!(value, expected);
    }

    kill_int(&mut child);
    wait_exit(&mut child);
}

#[test]
fn status_and_send_fail_fast_without_a_daemon() {
    let dir = scratch("nodmn");
    write_project(&dir);
    let runtime = dir.join("runtime");

    for args in [&["status"][..], &["send", "status"][..]] {
        let out = carma(&dir, &runtime, args);
        assert!(!out.status.success(), "{args:?} must fail without a daemon");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("no carma daemon"),
            "{args:?} stderr must name the missing daemon: {stderr}"
        );
    }
}

#[test]
fn second_daemon_on_the_same_project_is_refused() {
    let dir = scratch("twodmn");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut first = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["daemon"]);
    assert!(!out.status.success(), "second daemon must be refused");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("already running"),
        "refusal must name the running daemon: {stderr}"
    );

    kill_int(&mut first);
    wait_exit(&mut first);
}

#[test]
fn stale_socket_is_rebound_after_a_dirty_exit() {
    let dir = scratch("stale");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut first = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // Kill without cleanup: the socket file survives.
    Command::new("kill")
        .args(["-KILL", &first.id().to_string()])
        .status()
        .unwrap();
    wait_exit_any(&mut first);
    assert!(socket.exists(), "dirty exit must leave the socket file");

    // The next daemon must rebind the stale socket and serve (poll until it
    // accepts again, since the stale file predates the rebind).
    let mut second = spawn_daemon(&dir, &runtime);
    let response = wait_serving(
        &socket,
        r#"{"v":1,"id":"abc","type":"request","cmd":"status"}"#,
    );
    let env: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(env["type"], "ok");

    kill_int(&mut second);
    wait_exit(&mut second);
}

#[test]
fn socket_falls_back_to_tmp_without_xdg_runtime_dir() {
    let dir = scratch("fallback");
    write_project(&dir);
    let slug = dir.file_name().unwrap().to_str().unwrap();
    let socket = Path::new("/tmp").join("carma").join(format!("{slug}.sock"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["daemon"])
        .current_dir(&dir)
        .env_remove("XDG_RUNTIME_DIR")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma daemon must start");
    wait_for_socket(&socket);

    let response = raw_request(
        &socket,
        r#"{"v":1,"id":"abc","type":"request","cmd":"status"}"#,
    );
    let env: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(env["id"], "abc");

    kill_int(&mut child);
    wait_exit(&mut child);
    assert!(!socket.exists(), "SIGINT must remove the socket");
}

/// Retries one raw request until the daemon answers, or fails after 10 s
/// (used where the socket file can predate the accepting daemon).
fn wait_serving(socket: &Path, line: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(mut stream) = UnixStream::connect(socket) {
            if writeln!(stream, "{line}").is_ok() {
                let mut response = String::new();
                if BufReader::new(stream).read_line(&mut response).is_ok() {
                    return response;
                }
            }
        }
        assert!(Instant::now() < deadline, "daemon did not start serving");
        std::thread::sleep(Duration::from_millis(20));
    }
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

/// Waits for `child` to exit regardless of its status (used after a SIGKILL).
fn wait_exit_any(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => panic!("daemon did not exit in time"),
            Err(e) => panic!("wait failed: {e}"),
        }
    }
}
