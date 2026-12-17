//! The daemon's dead-synth handling: with `CARMA_MIDI=transport` the daemon
//! renders its midi clip lines through the midi socket transport (even under
//! fake audio, so the scenario runs headless), and the `carma synth` process
//! answers the render windows. Killing the synth mid-playback leaves the
//! daemon alive, its midi lines silent, and one `error` event on the wire; a
//! restarted synth re-attaches without touching the running session.

use std::io::{BufRead, BufReader, Read, Write};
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
/// playback session runs long enough to kill the synth mid-take.
fn write_midi_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "id": "in-1", "name": "Fake Input 1", "hardware_channels": [1, 2] } ],
    "outputs": [ { "id": "out-main", "name": "Fake Headphones", "hardware_channels": [1, 2] } ]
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

fn spawn_daemon(dir: &Path, runtime: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["daemon"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("CARMA_CAPTURE", "fake")
        .env("CARMA_MIDI", "transport")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma daemon must start")
}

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

fn kill_int(child: &Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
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

#[test]
fn a_dead_synth_leaves_the_daemon_alive_and_broadcasts_an_error_event() {
    let dir = scratch("ok");
    let runtime = scratch("rt");
    write_midi_project(&dir);
    let control = control_socket(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&control);
    std::thread::sleep(Duration::from_millis(100)); // daemon settles on the project
    let errors = ErrorSubscriber::connect(&dir, &runtime);

    let mut synth = spawn_synth(&dir, &runtime);
    // Midis must play back with the synth answering the render windows.
    let play = send(&dir, &runtime, &["play"]);
    assert!(
        play["lines"].as_u64().unwrap_or(0) >= 1,
        "play must start a session with the midi line: {play}"
    );
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        errors.error_events().is_empty(),
        "no error while the synth is alive: {:?}",
        errors.error_events()
    );

    // Kill the synth mid-playback: the daemon keeps serving, one error event
    // names the dead instrument, and the session is untouched (still
    // playing, answering status).
    kill_int(&synth);
    let _ = synth.wait();
    let seen = errors.wait_for_errors(1, Duration::from_secs(5));
    assert!(
        !seen.is_empty(),
        "a dead synth must broadcast an error event"
    );
    assert!(
        seen.iter().all(|l| l.contains("synth")),
        "the error must name the dead synth: {seen:?}"
    );
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(
        status["state"], "playing",
        "the daemon must keep serving with the session untouched: {status}"
    );

    // A restarted synth re-attaches: the channel is served again and no
    // second error follows while it answers.
    let mut synth2 = spawn_synth(&dir, &runtime);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        errors.error_events().len(),
        1,
        "a re-attached synth must not error again"
    );
    let status = send(&dir, &runtime, &["status"]);
    assert_eq!(status["state"], "playing");
    send(&dir, &runtime, &["stop"]);
    kill_int(&synth2);
    let _ = synth2.wait();
    kill_int(&daemon);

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
    let mut stderr = String::new();
    let _ = daemon.stderr.take().unwrap().read_to_string(&mut stderr);
    let _ = stderr;
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
}
