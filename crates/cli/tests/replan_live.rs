//! End-to-end live re-plan at the command boundary: with a daemon running a
//! clip playback session under `CARMA_CAPTURE=fake`, `carma config set
//! playback.loops[0].end` grows the region and notifies the daemon, which
//! re-plans the running session at the next render boundary — the session is
//! not restarted (position keeps cycling) and a later edit + `send stop`
//! still lands. The audible re-plan itself is asserted at the engine level
//! (the in-process plan swap); here the command boundary verifies the wiring:
//! the notify is accepted, the session keeps running across it, and reload is
//! still honoured.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_replan_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 48k stereo 24-bit WAV fixture of constant amplitude.
fn write_wav24_stereo(path: &Path, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body_len = frames * 2 * 3;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48000u32.to_le_bytes());
    bytes.extend_from_slice(&(48000u32 * 2 * 3).to_le_bytes());
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    let scaled = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
    for _ in 0..frames * 2 {
        bytes.extend_from_slice(&scaled.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

/// A clip playback project with one 4 s clip and a forever loop `[0, end_frames)`.
fn write_project(dir: &Path, loop_end_frames: u64) {
    write_wav24_stereo(&dir.join("media/tone.wav"), 192_000, 0.25);
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "format": "carma.project",
  "version": {{ "major": 1, "minor": 0 }},
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "outputs": [
      {{ "alias": "out-main" }},
      {{ "alias": "out-other" }}
    ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "clip-1", "position": {{ "audio": 0 }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [
    {{ "id": "loop-1", "start": {{ "audio": 0 }}, "end": {{ "audio": {} }}, "repeat_count": "forever", "enabled": true }}
  ] }},
  "buses": [
    {{ "id": "bus-master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
            282_240_000,
            loop_end_frames * 5880
        ),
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

/// A connection subscribed to `position`, returning a reader with a timeout.
fn position_subscriber(socket: &Path) -> BufReader<UnixStream> {
    let mut stream = UnixStream::connect(socket).expect("connect to control socket");
    writeln!(
        stream,
        r#"{{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["position"]}}"#
    )
    .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(400)));
    reader
}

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
fn mid_session_loop_end_growth_replans_without_restarting() {
    ensure_catalog();
    let dir = scratch("loopgrow");
    write_project(&dir, 96000);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let mut reader = position_subscriber(&socket);

    // Start a clip playback session.
    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        out.status.success(),
        "send play: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Position events flow.
    let p1 = next_position(&mut reader).expect("position event");
    std::thread::sleep(Duration::from_millis(60));
    let p2 = next_position(&mut reader).expect("position event");
    assert!(p2 >= p1, "position must advance at the start");

    // Grow the loop end mid-session: `config set` writes the file and notifies
    // the daemon, which re-plans the running session at a boundary. The
    // session is not restarted — position keeps flowing.
    // 4 s = 192000 frames = 1128960000 ticks (up from 2 s = 564480000 ticks).
    let out = carma(
        &dir,
        &runtime,
        &["config", "set", "playback.loops[0].end.audio", "1128960000"],
    );
    assert!(
        out.status.success(),
        "config set loop end mid-session: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val = carma(
        &dir,
        &runtime,
        &["config", "get", "playback.loops[0].end.audio"],
    );
    assert_eq!(
        serde_json::from_str::<u64>(String::from_utf8_lossy(&val.stdout).trim()).unwrap_or(0),
        1_128_960_000
    );

    // Position keeps flowing after the change.
    let q1 = next_position(&mut reader).expect("position after change");
    std::thread::sleep(Duration::from_millis(60));
    let q2 = next_position(&mut reader).expect("position after change");
    assert!(
        q2 >= q1,
        "position must keep advancing across the re-plan: {q1} <= {q2}"
    );

    // reload is still honoured and the session stops cleanly.
    let out = carma(&dir, &runtime, &["send", "reload"]);
    assert!(
        out.status.success(),
        "send reload mid-session: {}",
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

#[test]
fn mid_session_bus_route_change_swaps_the_sink_without_a_glitch() {
    ensure_catalog();
    let dir = scratch("route");
    write_project(&dir, 96000);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let mut reader = position_subscriber(&socket);
    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        out.status.success(),
        "send play: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Audio reaches the running session at the plan-time route.
    let p1 = next_position(&mut reader).expect("position event");
    std::thread::sleep(Duration::from_millis(60));
    let p2 = next_position(&mut reader).expect("position event");
    assert!(p2 >= p1, "position must advance at the start");

    // Re-route the master bus to the second output port mid-playback: config
    // set writes the doc and notifies the daemon, which drains the old sink
    // and swaps at a boundary. The session is not restarted — position keeps
    // flowing and the audible swap itself is asserted at the engine level.
    let out = carma(
        &dir,
        &runtime,
        &["config", "set", "buses[0].channel.output.port", "out-other"],
    );
    assert!(
        out.status.success(),
        "config set bus route mid-session: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let val = carma(
        &dir,
        &runtime,
        &["config", "get", "buses[0].channel.output.port"],
    );
    assert_eq!(
        serde_json::from_str::<String>(String::from_utf8_lossy(&val.stdout).trim())
            .unwrap_or_default(),
        "out-other"
    );

    // Position keeps flowing across the route swap (no restart, no silence).
    let q1 = next_position(&mut reader).expect("position after swap");
    std::thread::sleep(Duration::from_millis(60));
    let q2 = next_position(&mut reader).expect("position after swap");
    assert!(
        q2 >= q1,
        "position must keep advancing across the sink swap: {q1} <= {q2}"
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
const LABEL: &str = "replan_live";
