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
        .env("CARMA_CAPTURE", "fake")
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

    for args in [
        &["status"][..],
        &["send", "status"][..],
        &["send", "record"][..],
        &["send", "stop"][..],
    ] {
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

// --- Ticket 01: record/stop takes through the daemon ---

use recorder::read_wav_header;

/// A project with two fake-routable inputs (first mono, second stereo) and no
/// metronome.
fn write_inputs_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [
      {"id": "in-mono", "name": "Fake Input 1", "direction": "input", "hardware_channels": [2]},
      {"id": "in-stereo", "name": "Fake Input 2", "direction": "input", "hardware_channels": [1, 2]}
    ],
    "outputs": [
      {"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}
    ]
  }
}"#,
    )
    .unwrap();
}

/// A project with the metronome enabled (fake-routable to "Fake Headphones")
/// at 480 bpm 4/4, so one count-off bar is exactly 0.5 s.
fn write_metronome_project(dir: &Path, count_off_bars: u64) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [
      {{"id": "in-stereo", "name": "Fake Input 2", "direction": "input", "hardware_channels": [1, 2]}}
    ],
    "outputs": [
      {{"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}}
    ]
  }},
  "metronome": {{
    "enabled": true,
    "count_off_bars": {count_off_bars},
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "out-main"}}
  }},
  "tempo": [{{"at": {{"beats": 0}}, "bpm": 480.0}}],
  "meter": [{{"at": {{"beats": 0}}, "numerator": 4, "denominator": 4}}]
}}"#
        ),
    )
    .unwrap();
}

/// Runs `carma status` and parses the printed snapshot as JSON.
fn status_value(dir: &Path, runtime: &Path) -> serde_json::Value {
    let out = carma(dir, runtime, &["status"]);
    assert!(
        out.status.success(),
        "status must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}

/// The soak in `dir`; `send record` already returned its ok result.
fn media_wavs(dir: &Path) -> Vec<PathBuf> {
    let dir = dir.join("media");
    if !dir.exists() {
        return Vec::new();
    }
    std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
        .collect()
}

/// Decodes the 24-bit PCM body of a WAV as interleaved stereo f32.
fn wav_samples(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let mut out = Vec::with_capacity(bytes.len() / 3);
    for chunk in bytes[44..].as_chunks::<3>().0 {
        let mut raw =
            i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
        if raw & 0x800000 != 0 {
            raw -= 0x1000000;
        }
        out.push(raw as f32 / 8_388_607.0);
    }
    out
}

#[test]
fn send_record_stop_round_trip_with_growing_position() {
    let dir = scratch("roundtrip");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let project_bytes = std::fs::read(dir.join("project.json")).unwrap();
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // `send record` starts the take on the first input and reports the default
    // destination under media/.
    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(
        rec.status.success(),
        "send record must exit 0: {}",
        String::from_utf8_lossy(&rec.stderr)
    );
    let rec_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&rec.stdout).trim()).unwrap();
    let out_path = rec_json["out"]
        .as_str()
        .expect("record result carries out")
        .to_string();
    assert!(
        out_path.contains("media/take_"),
        "default destination is media/take_<ts>.wav, got {out_path}"
    );

    // status reports recording with a growing written-frame count and the take
    // destination while the take runs.
    let s1 = status_value(&dir, &runtime);
    assert_eq!(s1["state"], "recording");
    assert_eq!(s1["take"]["out"], out_path.as_str());
    let p1 = s1["position"].as_u64().expect("position is a frame count");
    std::thread::sleep(Duration::from_millis(250));
    let s2 = status_value(&dir, &runtime);
    let p2 = s2["position"].as_u64().expect("position is a frame count");
    assert!(p2 > p1, "position must grow while recording: {p1} -> {p2}");

    // A second record while recording is refused before anything changes.
    let dup = carma(&dir, &runtime, &["send", "record"]);
    assert!(!dup.status.success(), "second record must be refused");
    let dup_err = String::from_utf8_lossy(&dup.stderr);
    assert!(
        dup_err.contains("already recording"),
        "refusal must name the active take: {dup_err}"
    );

    // stop finalizes the take and reports the written frames.
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        stop.status.success(),
        "send stop must exit 0: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let stop_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&stop.stdout).trim()).unwrap();
    let frames = stop_json["written_frames"]
        .as_u64()
        .expect("stop reports frames");
    assert!(frames > 1000, "take must capture real frames, got {frames}");

    // The WAV is valid 48 kHz stereo 24-bit and matches the reported frames.
    let h = read_wav_header(&dir.join(&out_path)).unwrap();
    assert_eq!(h.sample_rate, 48_000);
    assert_eq!(h.channels, 2);
    assert_eq!(h.bits_per_sample, 24);
    assert_eq!(
        u64::from(h.num_frames),
        frames,
        "header must match the report"
    );

    // status returns to the stable idle snapshot.
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    // The project file is byte-identical across the whole round trip.
    assert_eq!(
        std::fs::read(dir.join("project.json")).unwrap(),
        project_bytes,
        "the daemon must never write the project file"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_stop_while_idle_is_refused() {
    let dir = scratch("idlestop");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "stop"]);
    assert!(!out.status.success(), "stop without a take must be refused");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not recording"),
        "refusal must say nothing is recording: {stderr}"
    );
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_record_reopens_the_project_file() {
    let dir = scratch("badproj");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // The daemon validated the file at start; breaking it afterwards must make
    // `record` fail at plan time instead of taking from a stale project.
    std::fs::write(dir.join("project.json"), b"{ not json").unwrap();
    let out = carma(&dir, &runtime, &["send", "record"]);
    assert!(
        !out.status.success(),
        "record on a broken project must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not a project"),
        "must report the broken project: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty(), "no take may be written");
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_record_without_input_ports_fails() {
    let dir = scratch("noinputs");
    write_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "record"]);
    assert!(
        !out.status.success(),
        "record without input ports must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no input ports"),
        "must report the missing inputs: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty(), "no take may be written");

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_click_stays_out_of_the_wav_via_the_daemon() {
    let dir = scratch("dmmet");
    write_metronome_project(&dir, 0);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    std::thread::sleep(Duration::from_millis(500));
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    let stop_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&stop.stdout).trim()).unwrap();
    let frames = stop_json["written_frames"].as_u64().unwrap();
    assert!(frames > 1000, "take must capture frames, got {frames}");

    // The WAV holds only the captured 1 kHz input sine: the click goes to the
    // output sink and must never leak into the recording, also via the daemon.
    let wavs = media_wavs(&dir);
    assert_eq!(wavs.len(), 1, "one take, got: {wavs:?}");
    let samples = wav_samples(&wavs[0]);
    for (f, samp) in samples.iter().enumerate() {
        let frame = (f / 2) as f64;
        let expected = (2.0 * std::f64::consts::PI * 1000.0 * frame / 48_000.0).sin() as f32;
        assert!(
            (samp - expected).abs() < 1e-3,
            "frame {f} deviates from pure input (click leaked?)"
        );
    }

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_count_off_pre_roll_is_cut_from_the_take() {
    let dir = scratch("countoff");
    // One 0.5 s bar of pre-roll at 480 bpm 4/4.
    write_metronome_project(&dir, 1);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let started = Instant::now();
    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    std::thread::sleep(Duration::from_millis(1200));
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    let elapsed = started.elapsed();
    let stop_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&stop.stdout).trim()).unwrap();
    let frames = stop_json["written_frames"].as_u64().unwrap();

    // The take starts after the count-off pre-roll: the recorded length is the
    // capture window minus one bar (24000 frames), not the whole wait.
    let expected = elapsed.as_secs_f64() * 48_000.0 - 24_000.0;
    assert!(
        (frames as f64 - expected).abs() < 48_000.0 * 0.4,
        "take length must cut the 0.5 s pre-roll: {frames} vs {expected:.0}"
    );
    assert!(
        (frames as f64) < elapsed.as_secs_f64() * 48_000.0 - 12_000.0,
        "take must not include the pre-roll: {frames} for {:.2}s",
        elapsed.as_secs_f64()
    );

    let wavs = media_wavs(&dir);
    assert_eq!(wavs.len(), 1, "one take, got: {wavs:?}");
    let h = read_wav_header(&wavs[0]).unwrap();
    assert_eq!(
        u64::from(h.num_frames),
        frames,
        "header must match the report"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sigint_during_take_finalizes_wav_and_removes_socket() {
    let dir = scratch("siginttake");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    let rec_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&rec.stdout).trim()).unwrap();
    let out_path = dir.join(rec_json["out"].as_str().unwrap());
    std::thread::sleep(Duration::from_millis(500));

    kill_int(&mut child);
    wait_exit(&mut child);
    assert!(!socket.exists(), "SIGINT must remove the socket");

    // The active take is finalized: valid WAV with captured frames.
    let h = read_wav_header(&out_path).unwrap();
    assert_eq!(h.sample_rate, 48_000);
    assert!(h.num_frames > 0, "take must not be empty");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sigterm_during_take_finalizes_wav_and_removes_socket() {
    let dir = scratch("sigtermtake");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    let rec_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&rec.stdout).trim()).unwrap();
    let out_path = dir.join(rec_json["out"].as_str().unwrap());
    std::thread::sleep(Duration::from_millis(500));

    let status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill -TERM must run");
    assert!(status.success());
    wait_exit(&mut child);
    assert!(!socket.exists(), "SIGTERM must remove the socket");

    let h = read_wav_header(&out_path).unwrap();
    assert_eq!(h.sample_rate, 48_000);
    assert!(h.num_frames > 0, "take must not be empty");

    std::fs::remove_dir_all(&dir).ok();
}
