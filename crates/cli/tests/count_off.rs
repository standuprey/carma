//! Command-boundary scenarios for the count-off transport state: a take with
//! `metronome.count_off_bars > 0` reports `count-off` first and `recording`
//! once capture splits, `carma send record` re-issued inside the pre-roll
//! restarts the count-off from frame 0 leaving no stale WAV, and `carma send
//! stop` inside the pre-roll aborts with no take file and a distinct result.
//! Every scenario runs the real `carma` binary and daemon as subprocesses with
//! `CARMA_CAPTURE=fake`, so no PipeWire device is needed.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_co_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a project whose metronome counts off `count_off_bars` whole bars at
/// 480 bpm in 4/4 (a 6000-frame beat, a 24000-frame bar = 0.5 s of real-time
/// pre-roll per bar), so a one-bar count-off leaves ~half a second to issue
/// further commands before capture splits.
fn write_count_off_project(dir: &Path, count_off_bars: u64) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars}, "first_beat": {{"frequency_hz": 880, "gain": 0.8}}, "other_beats": {{"frequency_hz": 440, "gain": 0.6}}, "output": {{"port": "out-main"}} }},
  "tempo": [ {{"bpm": 480}} ],
  "meter": [ {{"numerator": 4}} ]
}}"#
        ),
    )
    .unwrap();
}

/// Starts `carma daemon -c project.json` in `dir` under the given runtime dir.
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
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => panic!("daemon did not exit in time"),
            Err(e) => panic!("wait failed: {e}"),
        }
    }
}

/// The socket path the daemon computes for a scratch project.
fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

/// Runs one `carma send <cmd>` from `dir`, asserting exit 0 and returning the
/// printed `result` JSON of the `ok` response.
fn send(dir: &Path, runtime: &Path, cmd: &str) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["send", cmd])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "send {cmd} must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

fn status_value(dir: &Path, runtime: &Path) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["status"])
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "status must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

fn media_wav_count(dir: &Path) -> usize {
    let media = dir.join("media");
    if !media.exists() {
        return 0;
    }
    std::fs::read_dir(&media)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("wav"))
        .count()
}

/// Resolves the last registered take source's global audio file.
fn source_audio_file(dir: &Path) -> PathBuf {
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    let audio_id = doc["sources"]
        .as_array()
        .and_then(|s| s.last())
        .and_then(|s| s["audio"].as_str())
        .expect("take source has an audio ref");
    let audio = config::library::get_audio(audio_id).expect("global audio entry");
    config::library::audio_file(&audio)
}

/// Pumps `carma status` until `state` matches, or fails after the deadline.
fn wait_for_state(dir: &Path, runtime: &Path, state: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = status_value(dir, runtime);
        if status["state"] == state {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "status never reached {state}, got {}",
            status["state"]
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn count_off_take_reports_count_off_then_recording_and_finalizes_one_wav() {
    ensure_catalog();
    let dir = scratch("state");
    let runtime = scratch("state_runtime");
    write_count_off_project(&dir, 1);
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);
    // The control socket answers a connect; the daemon is live.
    assert!(UnixStream::connect(&socket).is_ok());

    // record: ok, and status first reports count-off with pre-roll frames.
    let rec = send(&dir, &runtime, "record");
    assert!(rec.get("out").and_then(|o| o.as_str()).is_some());
    std::thread::sleep(Duration::from_millis(60));
    let status = status_value(&dir, &runtime);
    assert_eq!(status["state"], "count-off");
    let position = status["position"].as_u64().unwrap();
    assert!(
        position > 0 && position < 24_000,
        "pre-roll position must be inside the 24000-frame bar, got {position}"
    );
    assert_eq!(
        status["take"]["out"].as_str().unwrap(),
        rec["out"].as_str().unwrap()
    );

    // Once capture splits the state flips to recording.
    let recording = wait_for_state(&dir, &runtime, "recording");
    assert!(
        recording["position"].as_u64().unwrap() >= 24_000,
        "recording begins at the capture offset"
    );

    // A normal take end: the WAV is finalized, the daemon returns to idle.
    let stp = send(&dir, &runtime, "stop");
    assert!(stp.get("written_frames").and_then(|f| f.as_u64()).is_some());
    assert_eq!(status_value(&dir, &runtime)["state"], "idle");
    assert!(
        source_audio_file(&dir).exists(),
        "a completed take finalizes its WAV in the global library"
    );
    assert_eq!(
        media_wav_count(&dir),
        0,
        "the registered take moves out of project media"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
}

#[test]
fn record_during_count_off_restarts_from_frame_0_without_an_extra_wav() {
    ensure_catalog();
    let dir = scratch("restart");
    let runtime = scratch("restart_runtime");
    write_count_off_project(&dir, 1);
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // A first take runs its count-off for a while.
    send(&dir, &runtime, "record");
    std::thread::sleep(Duration::from_millis(250));
    let before = status_value(&dir, &runtime);
    assert_eq!(before["state"], "count-off");
    assert!(before["position"].as_u64().unwrap() > 8_000);

    // record re-issued mid-pre-roll is accepted: the count-off restarts near
    // frame 0 instead of refusing.
    let restarted = send(&dir, &runtime, "record");
    assert!(restarted.get("out").and_then(|o| o.as_str()).is_some());
    std::thread::sleep(Duration::from_millis(60));
    let after = status_value(&dir, &runtime);
    assert_eq!(after["state"], "count-off");
    let after_pos = after["position"].as_u64().unwrap();
    assert!(
        after_pos < 6_000,
        "the restarted count-off must be near frame 0, got {after_pos}"
    );
    assert_eq!(
        media_wav_count(&dir),
        1,
        "the aborted take must not leave a stale WAV beside the fresh placeholder"
    );

    // Aborting the restarted take leaves no WAV at all.
    let stp = send(&dir, &runtime, "stop");
    assert_eq!(stp["aborted"], "count-off");
    assert_eq!(status_value(&dir, &runtime)["state"], "idle");
    assert_eq!(media_wav_count(&dir), 0, "an aborted take leaves no WAV");

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&runtime).ok();
}

#[test]
fn stop_during_count_off_aborts_with_no_wav_and_a_distinct_result() {
    ensure_catalog();
    let dir = scratch("abort");
    let runtime = scratch("abort_runtime");
    write_count_off_project(&dir, 1);
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    send(&dir, &runtime, "record");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(status_value(&dir, &runtime)["state"], "count-off");

    // Stop inside the pre-roll: the abort is reported distinctly from a
    // normal take end, the daemon goes idle and no take file exists.
    let stp = send(&dir, &runtime, "stop");
    assert_eq!(stp["aborted"], "count-off");
    assert!(
        stp.get("written_frames").is_none(),
        "an abort must not claim a written frame count"
    );
    assert_eq!(status_value(&dir, &runtime)["state"], "idle");
    assert_eq!(
        media_wav_count(&dir),
        0,
        "an aborted count-off leaves no WAV"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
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
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "count_off";
