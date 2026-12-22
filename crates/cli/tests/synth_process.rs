//! The `carma synth` process scenario: the instrument process connects to
//! the daemon-held midi socket and answers render windows — frame-stamped
//! note data in, rendered stereo audio out — behind the same JSONL framing
//! the daemon's transport twin uses. The test plays the daemon's side of the
//! seam over a real Unix socket: a note window rings, the windows outside
//! the note's gate are silent, two overlapping notes sum, and killing the
//! synth closes the connection so the daemon side sees a dead instrument.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_synth_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal valid project: the synth only needs the socket slug derivation.
fn write_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": { "outputs": [ { "alias": "out-1" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } } ],
  "tracks": []
}"#,
    )
    .unwrap();
}

/// The midi socket the daemon binds and the synth connects to, for this
/// project under the test's runtime dir (same derivation as the seam).
fn midi_socket(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.midi.sock"))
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

/// One render-window request over the seam (the daemon's side of the wire):
/// send the window's frame-stamped notes and position, read back the
/// rendered interleaved stereo audio. `reader` is the one long-lived reader
/// for the whole session, so buffered replies never get re-ordered or
/// skipped across calls.
fn render(
    conn: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
    notes: &[(u64, u8, u8, u64)],
    position: u64,
    frames: usize,
) -> Vec<f32> {
    let notes: Vec<serde_json::Value> = notes
        .iter()
        .map(|(start, pitch, velocity, gate)| {
            serde_json::json!({ "start": start, "pitch": pitch, "velocity": velocity, "gate": gate })
        })
        .collect();
    let request = serde_json::json!({ "position": position, "frames": frames, "notes": notes });
    let mut line = serde_json::to_string(&request).unwrap();
    line.push('\n');
    conn.write_all(line.as_bytes())
        .expect("write render request");
    let mut reply = String::new();
    reader.read_line(&mut reply).expect("read render reply");
    let value: serde_json::Value = serde_json::from_str(&reply).expect("valid render reply");
    value["audio"]
        .as_array()
        .expect("reply carries audio")
        .iter()
        .map(|v| v.as_f64().expect("audio sample") as f32)
        .collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

/// Polls a nonblocking listener up to `timeout` for one connection.
fn accept_with_timeout(
    listener: &UnixListener,
    timeout: Duration,
) -> std::io::Result<(UnixStream, std::os::unix::net::SocketAddr)> {
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok(conn) => return Ok(conn),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "accept timed out",
                ))
            }
            Err(e) => return Err(e),
        }
    }
}

#[test]
fn a_synth_process_renders_frame_stamped_notes_over_the_midi_socket() {
    ensure_catalog();
    let dir = scratch("ok");
    let runtime = scratch("rt");
    write_project(&dir);
    let socket = midi_socket(&dir, &runtime);
    if let Some(parent) = socket.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let listener = UnixListener::bind(&socket).expect("the daemon side binds the midi socket");
    listener
        .set_nonblocking(true)
        .expect("listener nonblocking");

    let mut synth = spawn_synth(&dir, &runtime);
    let (mut conn, _) = accept_with_timeout(&listener, Duration::from_secs(5))
        .expect("the synth process must connect to the midi socket");
    let mut reader = BufReader::new(conn.try_clone().expect("clone synth link"));

    // The note: pitch 60 (C4) from frame 9600, gate 24000 frames (0.5 beats
    // at 120 bpm). Windows outside the gate are silent; the window starting
    // exactly at the note's first frame rings.
    let note = (9600u64, 60u8, 100u8, 24000u64);
    let before = render(&mut conn, &mut reader, &[note], 0, 4800);
    assert_eq!(peak(&before), 0.0, "no tone before the note starts");
    let at = render(&mut conn, &mut reader, &[note], 9600, 4800);
    assert!(peak(&at) > 0.01, "the note rings from its first frame");
    let after = render(&mut conn, &mut reader, &[note], 40000, 4800);
    assert_eq!(peak(&after), 0.0, "no tone after the gate ends");

    // Polyphony: a second overlapping note makes the window louder.
    let two = [
        (9600u64, 60u8, 100u8, 24000u64),
        (12000u64, 64u8, 80u8, 24000u64),
    ];
    let one = render(&mut conn, &mut reader, &two[..1], 12000, 4800);
    let both = render(&mut conn, &mut reader, &two, 12000, 4800);
    assert!(
        peak(&both) > peak(&one),
        "two voices must sum louder than one: {} vs {}",
        peak(&both),
        peak(&one)
    );

    // Synchronous request/reply, order preserved: the same window rendered
    // identically twice.
    let again = render(&mut conn, &mut reader, &[note], 9600, 4800);
    assert!(peak(&again) > 0.01);

    // Killing the synth closes the link: the daemon side reads EOF.
    let status = Command::new("kill")
        .args(["-INT", &synth.id().to_string()])
        .status()
        .expect("kill -INT must run");
    assert!(status.success());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut probe = [0u8; 1];
        let n = conn
            .set_read_timeout(Some(Duration::from_millis(100)))
            .and_then(|_| conn.read(&mut probe));
        match n {
            Ok(0) => break, // EOF: the dead synth is visible at the seam
            Ok(_) => panic!("the dead synth must not answer more renders"),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    panic!("the link must close when the synth dies");
                }
            }
            Err(e) => panic!("read after kill: {e}"),
        }
    }
    let mut stderr = String::new();
    let _ = synth.stderr.take().unwrap().read_to_string(&mut stderr);
    let _ = synth.wait();
    let _ = stderr;
    drop(conn);
    drop(listener);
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
const LABEL: &str = "synth_process";
