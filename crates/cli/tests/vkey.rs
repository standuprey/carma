//! Command-boundary scenario for the `carma vkey` terminal client under a
//! pty (`script`): mapped keys echo their mapping and send `note` on/off
//! only while a midi take records; outside a take they echo but send
//! nothing; unmapped keys are ignored; the take's merged clip reflects the
//! played pitch, velocity and gate.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_vkey_{}_{}", label, std::process::id()));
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

fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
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

/// Runs `carma send <args...>` from `dir`, asserting exit 0 and returning
/// the printed `result` JSON of the `ok` response.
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

/// Spawns `carma vkey` under `script` so it sees a real terminal (raw mode,
/// key events), talking to the daemon over the shared runtime dir.
fn spawn_vkey(dir: &Path, runtime: &Path) -> Child {
    let carma = env!("CARGO_BIN_EXE_carma");
    Command::new("script")
        .args(["-qec", &format!("{carma} vkey"), "/dev/null"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("CARMA_CAPTURE", "fake")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("script must start")
}

/// Feeds one key byte into the vkey's pty.
fn press(stdin: &mut ChildStdin, key: char) {
    stdin.write_all(&[key as u8]).expect("feed key");
    stdin.flush().expect("flush key");
}

/// Drains a child's stdout on a background thread so the test never blocks
/// on a full pipe.
struct OutputCollector {
    text: Arc<Mutex<String>>,
}

impl OutputCollector {
    fn start(pipe: ChildStdout) -> Self {
        let text = Arc::new(Mutex::new(String::new()));
        let owned = Arc::clone(&text);
        std::thread::spawn(move || {
            let mut pipe = pipe;
            let mut buf = [0u8; 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut t = owned.lock().unwrap();
                        t.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                }
            }
        });
        Self { text }
    }

    /// Normalized accumulated output (`\r\n` → `\n`, so pty line endings and
    /// search needles line up).
    fn text(&self) -> String {
        self.text.lock().unwrap().replace("\r\n", "\n")
    }

    fn wait_for(&self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let needle = needle.replace('\n', "\r\n");
        while Instant::now() < deadline {
            if self.text().contains(&needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}

#[test]
fn vkey_echoes_mapped_presses_and_only_sends_notes_during_a_midi_take() {
    ensure_catalog();
    let dir = scratch("ok");
    let runtime = scratch("rt");
    write_midi_project(&dir);
    let socket = socket_path(&dir, &runtime);
    let mut daemon = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);
    std::thread::sleep(Duration::from_millis(100)); // daemon settles on the project

    let mut vkey = spawn_vkey(&dir, &runtime);
    let mut stdin = vkey.stdin.take().expect("vkey stdin");
    let out = OutputCollector::start(vkey.stdout.take().expect("vkey stdout"));
    let stderr = String::new();

    // The keymap is printed on start.
    assert!(
        out.wait_for("keymap", Duration::from_secs(5)),
        "vkey must print its keymap on start; stderr={stderr}"
    );

    // Outside a take: a mapped press echoes its mapping but sends nothing.
    press(&mut stdin, 'a');
    assert!(
        out.wait_for("C4 pitch 60 velocity 100", Duration::from_secs(2)),
        "a mapped press must echo its mapping; stderr={stderr}"
    );
    press(&mut stdin, 'a'); // closes the note (dumb-pty "release")
    assert!(
        out.wait_for("C4 pitch 60 off", Duration::from_secs(2)),
        "closing the key must echo; stderr={stderr}"
    );
    // An unmapped key changes nothing (no echo, no send).
    press(&mut stdin, 'q');
    std::thread::sleep(Duration::from_millis(200));

    // Start a midi take; the vkey learns it is recording from state/status.
    let rec = send(&dir, &runtime, &["record", "--track", "trk-m"]);
    assert_eq!(rec["track"], serde_json::json!("trk-m"));
    std::thread::sleep(Duration::from_millis(400));

    // During the take: one held 'a' (~80 ms) sends its note on and off.
    press(&mut stdin, 'a');
    std::thread::sleep(Duration::from_millis(80));
    press(&mut stdin, 'a');
    std::thread::sleep(Duration::from_millis(150));

    let stop = send(&dir, &runtime, &["stop"]);
    assert_eq!(stop["notes"], serde_json::json!(1));

    // The take merged exactly the one in-take note: the outside-take and the
    // unmapped presses never sent anything.
    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let track = doc["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "trk-m")
        .unwrap();
    let clips = track["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 1, "the take must merge one clip: {text}");
    let notes = clips[0]["content"]["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 1, "exactly one pushed note expected: {text}");
    assert_eq!(notes[0]["pitch"], 60);
    assert_eq!(notes[0]["velocity"], 100);
    assert!(
        notes[0]["gate"]["beats"].as_f64().unwrap() > 0.0,
        "the gate must follow the hold time: {text}"
    );

    drop(stdin);
    let _ = vkey.kill();
    let _ = vkey.wait();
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
const LABEL: &str = "vkey";
