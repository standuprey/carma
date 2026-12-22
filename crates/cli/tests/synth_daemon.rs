//! The daemon's plugin-host handling: with `CARMA_MIDI=transport` the daemon
//! renders its midi clip lines through the midi socket transport (even under
//! fake audio, so the scenarios run headless), spawns the `carma synth` host
//! from `CARMA_HOST` at start, and the host answers the render windows — for
//! the tone double over the stateless window protocol and for a registered
//! CLAP instrument over the session protocol. Killing the host mid-playback
//! leaves the daemon alive, its midi lines silent, and one `error` event on
//! the wire; a restarted host re-attaches without touching the running
//! session. A plain fake run never spawns or talks to a host process.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "carma_synth_daemon_{}_{}",
        label,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project with one midi track holding a one-bar clip of four notes, so a
/// playback session runs long enough to kill the synth mid-take. No
/// `instruments[]` registry: the midi line binds the tone double.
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
      "clips": [
        { "id": "clip-1", "position": { "beats": 0 }, "length": { "beats": 4 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 1 }, "pitch": 64, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 2 }, "pitch": 67, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 3 }, "pitch": 72, "velocity": 100, "gate": { "beats": 0.9 } }
          ] } }
      ] }
  ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
}

/// The compiled test-clap library, found by walking up from this test binary
/// to the profile's `libtest_clap.so` (cli lists it as a dev-dependency, so
/// the workspace builds it for these tests).
fn test_clap_library() -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let mut dir = exe.parent().expect("exe directory").to_path_buf();
    loop {
        let candidate = dir.join("libtest_clap.so");
        if candidate.exists() {
            return candidate;
        }
        if !dir.pop() {
            panic!("libtest_clap.so not found above {}", exe.display());
        }
    }
}

/// A project whose midi track references `instruments[]` entry `tone` (the
/// test-clap voice copied to a `.clap` path): the daemon-spawned host must
/// open a plugin session for it.
fn write_clap_project(dir: &Path) {
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    std::fs::copy(test_clap_library(), dir.join("plugins").join("tone.clap")).unwrap();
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
  "instruments": [ { "id": "tone", "format": "clap", "path": "plugins/tone.clap" } ],
  "tracks": [
    { "id": "trk-m", "name": "Keys", "type": "midi",
      "channel": { "gain": { "value": 1.0 }, "pan": { "value": 0.0 }, "mute": { "value": false },
                   "instrument": "tone", "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-1", "position": { "beats": 0 }, "length": { "beats": 4 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 1 }, "pitch": 64, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 2 }, "pitch": 67, "velocity": 100, "gate": { "beats": 0.9 } },
            { "at": { "beats": 3 }, "pitch": 72, "velocity": 100, "gate": { "beats": 0.9 } }
          ] } }
      ] }
  ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
}

/// Starts `carma daemon` with the fake surface plus the midi transport (or a
/// plain fake run when `use_transport` is false). `host` names a launcher
/// script the daemon spawns via `CARMA_HOST`; `CARMA_HOST_PID`/`CARMA_BIN`
/// are handed to the script so it can record its pid and exec the host.
fn spawn_daemon(dir: &Path, runtime: &Path, use_transport: bool, host: Option<&Path>) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carma"));
    command
        .args(["daemon"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("CARMA_CAPTURE", "fake");
    if use_transport {
        command.env("CARMA_MIDI", "transport");
    }
    if let Some(host) = host {
        let pid_file = dir.join("host.pid");
        let carma = env!("CARGO_BIN_EXE_carma");
        std::fs::write(
            dir.join("host.sh"),
            "#!/bin/sh\necho $$ > \"$CARMA_HOST_PID_FILE\"\nexec \"$CARMA_BIN\" synth -c project.json\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("host.sh"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        command
            .env("CARMA_HOST", host.to_string_lossy().into_owned())
            .env("CARMA_HOST_PID_FILE", pid_file)
            .env("CARMA_BIN", carma);
    }
    command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma daemon must start")
}

/// A manually started host (the reconnect step after a killed host).
fn spawn_synth(dir: &Path, runtime: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["synth", "-c", "project.json"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma synth must start")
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

fn control_socket(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

fn kill_int(pid: u32) {
    let status = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .expect("kill -INT must run");
    assert!(status.success());
}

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

/// Subscribes this connection to `error` events and drains them on a
/// background thread; `lines()` returns every line seen so far.
struct ErrorSubscriber {
    lines: Arc<Mutex<Vec<String>>>,
}

impl ErrorSubscriber {
    fn connect(dir: &Path, runtime: &Path) -> Self {
        let path = control_socket(dir, runtime);
        let mut stream = UnixStream::connect(&path).expect("subscribe must connect");
        let subscribe = serde_json::json!({
            "v": 1, "type": "request", "id": "errsub", "cmd": "subscribe",
            "events": ["error"],
        });
        let mut line = serde_json::to_string(&subscribe).unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).expect("write subscribe");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let owned = Arc::clone(&lines);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            loop {
                let mut text = String::new();
                match reader.read_line(&mut text) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => owned.lock().unwrap().push(text),
                }
            }
        });
        Self { lines }
    }

    fn error_events(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("\"type\":\"error\""))
            .cloned()
            .collect()
    }

    fn wait_for_errors(&self, count: usize, timeout: Duration) -> Vec<String> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let errors = self.error_events();
            if errors.len() >= count {
                return errors;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        self.error_events()
    }
}

fn stop_daemon(mut daemon: Child, dir: &Path, runtime: &Path) {
    let control = control_socket(dir, runtime);
    kill_int(daemon.id());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match daemon.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success(), "daemon must exit cleanly: {status:?}");
                break;
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => panic!("daemon did not exit"),
            Err(e) => panic!("daemon wait failed: {e}"),
        }
    }
    assert!(!control.exists(), "SIGINT must remove the control socket");
}

#[test]
fn a_killed_daemon_spawned_host_broadcasts_one_error_and_a_reconnect_serves_again() {
    ensure_catalog();
    let dir = scratch("ok");
    let runtime = scratch("rt");
    write_midi_project(&dir);
    let control = control_socket(&dir, &runtime);
    // The daemon spawns the host via the launcher script (so its pid is a
    // closed record the test can kill) instead of the default binary command.
    let script = dir.join("host.sh");
    let daemon = spawn_daemon(&dir, &runtime, true, Some(&script));
    wait_for_socket(&control);
    std::thread::sleep(Duration::from_millis(200)); // daemon settles + host connects
    let errors = ErrorSubscriber::connect(&dir, &runtime);

    // Midis must play back with the daemon-spawned host answering windows.
    let play = send(&dir, &runtime, &["play"]);
    assert!(
        play["lines"].as_u64().unwrap_or(0) >= 1,
        "play must start a session with the midi line: {play}"
    );
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        errors.error_events().is_empty(),
        "no error while the host is alive: {:?}",
        errors.error_events()
    );

    // Kill the host mid-playback: the daemon keeps serving, one error event
    // names the dead host, and the session stays up (still answering).
    let host_pid: u32 = std::fs::read_to_string(dir.join("host.pid"))
        .expect("the daemon-spawned host must record its pid")
        .trim()
        .parse()
        .expect("pid file holds a number");
    kill_int(host_pid);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && std::fs::read_to_string(dir.join("host.pid")).is_ok() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let seen = errors.wait_for_errors(1, Duration::from_secs(5));
    assert!(
        !seen.is_empty(),
        "a dead host must broadcast an error event"
    );
    assert!(
        seen.iter().all(|l| l.contains("synth")),
        "the error must name the dead host: {seen:?}"
    );
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(
        status["state"], "playing",
        "the daemon must keep serving with the session untouched: {status}"
    );

    // A restarted host re-attaches: the channel is served again and no
    // second error follows while it answers.
    let mut synth2 = spawn_synth(&dir, &runtime);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        errors.error_events().len(),
        1,
        "a re-attached host must not error again"
    );
    send(&dir, &runtime, &["stop"]);
    kill_int(synth2.id());
    let _ = synth2.wait();
    stop_daemon(daemon, &dir, &runtime);
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
}

#[test]
fn the_daemon_spawned_host_serves_a_loaded_clap_instrument() {
    ensure_catalog();
    let dir = scratch("clap");
    let runtime = scratch("clap-rt");
    write_clap_project(&dir);
    let control = control_socket(&dir, &runtime);
    // Default host command: the daemon respawns this binary's `synth`.
    let daemon = spawn_daemon(&dir, &runtime, true, None);
    wait_for_socket(&control);
    std::thread::sleep(Duration::from_millis(200));
    let errors = ErrorSubscriber::connect(&dir, &runtime);

    // Playing the midi track selects the registered instrument's session; a
    // refused or unloadable plugin would surface as an error within moments.
    let play = send(&dir, &runtime, &["play"]);
    assert!(
        play["lines"].as_u64().unwrap_or(0) >= 1,
        "play must start a session with the midi line: {play}"
    );
    std::thread::sleep(Duration::from_millis(600));
    assert!(
        errors.error_events().is_empty(),
        "the host must serve the loaded plugin without errors: {:?}",
        errors.error_events()
    );
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(status["state"], "playing", "the session keeps playing");
    send(&dir, &runtime, &["stop"]);
    stop_daemon(daemon, &dir, &runtime);
}

#[test]
fn a_plain_fake_run_never_binds_a_midi_socket() {
    ensure_catalog();
    let dir = scratch("fake");
    let runtime = scratch("fake-rt");
    write_midi_project(&dir);
    let control = control_socket(&dir, &runtime);
    let daemon = spawn_daemon(&dir, &runtime, false, None);
    wait_for_socket(&control);
    std::thread::sleep(Duration::from_millis(200));
    let midi = runtime.join("carma").join(format!(
        "{}.midi.sock",
        dir.file_name().unwrap().to_str().unwrap()
    ));
    assert!(
        !midi.exists(),
        "a fake run must never bind the midi transport (no host process)"
    );
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(
        status["state"], "idle",
        "the fake daemon answers without a host: {status}"
    );
    stop_daemon(daemon, &dir, &runtime);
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
const LABEL: &str = "synth_daemon";
