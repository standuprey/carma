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
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
      { "alias": "in-mono" },
      { "alias": "in-stereo" }
    ],
    "outputs": [
      { "alias": "out-main" }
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
      {{ "alias": "in-stereo" }}
    ],
    "outputs": [
      {{ "alias": "out-main" }}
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
    ensure_catalog();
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

    // The WAV moved into the global audio library, is valid 48 kHz stereo
    // 24-bit and matches the reported frames.
    let library_wav = source_audio_file(&dir);
    assert!(
        !dir.join(&out_path).exists(),
        "the registered take moves out of project media"
    );
    let h = read_wav_header(&library_wav).unwrap();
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

    // Take-finalize is the one sanctioned daemon write-back: the project file
    // now holds a `sources[]` entry referencing the recorded WAV (nothing else
    // about the document changed).
    let after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("project.json")).unwrap()).unwrap();
    let sources = after["sources"].as_array().expect("sources array");
    assert_eq!(sources.len(), 1, "one take source appended");
    assert!(sources[0].get("path").is_none(), "library ref has no path");
    let audio = config::library::get_audio(sources[0]["audio"].as_str().unwrap()).unwrap();
    assert_eq!(audio.sample_rate, 48000);
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.frames, frames);
    // Every other top-level key is byte-for-byte unchanged.
    let before: serde_json::Value = serde_json::from_slice(&project_bytes).unwrap();
    for k in before.as_object().unwrap().keys() {
        assert_eq!(
            before[k], after[k],
            "daemon write-back must touch only sources, changed {k}"
        );
    }

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_stop_while_idle_is_refused() {
    ensure_catalog();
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
fn send_record_accepts_an_input_port_override() {
    ensure_catalog();
    let dir = scratch("port");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // `-p in-stereo` selects the second input (stereo). The fake stereo source
    // puts the sine on both channels, so the take's right channel carries
    // signal instead of staying silent like the default mono input would.
    let rec = carma(&dir, &runtime, &["send", "record", "-p", "in-stereo"]);
    assert!(
        rec.status.success(),
        "send record -p must exit 0: {}",
        String::from_utf8_lossy(&rec.stderr)
    );
    let rec_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&rec.stdout).trim()).unwrap();
    let out_path = rec_json["out"].as_str().expect("record result carries out");

    let s = status_value(&dir, &runtime);
    assert_eq!(s["state"], "recording");
    assert_eq!(s["take"]["out"], out_path);

    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        stop.status.success(),
        "send stop must exit 0: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let samples = wav_samples(&source_audio_file(&dir));
    assert!(
        samples.chunks(2).any(|frame| frame[1].abs() > 0.5),
        "the requested stereo input must not record a silent right channel"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_record_with_unknown_port_fails_fast_and_stays_idle() {
    ensure_catalog();
    let dir = scratch("badport");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "record", "-p", "nope"]);
    assert!(
        !out.status.success(),
        "an unknown port id must fail the record"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unknown input alias \"nope\"")
            && stderr.contains("fake-input-1")
            && stderr.contains("fake-input-2"),
        "must name the missing alias and live hardware inputs: {stderr}"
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
fn send_record_rejects_bad_option_usage() {
    ensure_catalog();
    let dir = scratch("badopt");
    write_project(&dir);
    let runtime = dir.join("runtime");
    // Option errors surface before any daemon is needed.
    for (args, expect) in [
        (&["send", "record", "-p"][..], "missing value for -p"),
        (&["send", "record", "-d", "x"][..], "unknown option: -d"),
    ] {
        let out = carma(&dir, &runtime, args);
        assert!(!out.status.success(), "{args:?} must be a usage error");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expect),
            "{args:?} must report {expect}: {stderr}"
        );
    }
}

#[test]
fn send_record_reopens_the_project_file() {
    ensure_catalog();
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
    ensure_catalog();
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
    ensure_catalog();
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
    assert!(
        media_wavs(&dir).is_empty(),
        "registered take left project media"
    );
    let samples = wav_samples(&source_audio_file(&dir));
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
    ensure_catalog();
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

    let h = read_wav_header(&source_audio_file(&dir)).unwrap();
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
    ensure_catalog();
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
    ensure_catalog();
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

// --- Ticket 02: state / position / error events to subscribers ---

/// A persistent control connection: writer for requests, reader for
/// responses and events. The reader owns a buffer so lines are never lost
/// between reads (a fresh BufReader per line would drop buffered bytes).
struct ControlConn {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl ControlConn {
    fn connect(socket: &Path) -> Self {
        let writer = UnixStream::connect(socket).expect("connect to control socket");
        let reader = BufReader::new(writer.try_clone().expect("clone control stream"));
        Self { writer, reader }
    }

    /// Sends one request and reads exactly one response (events stay queued
    /// in `reader` for later reads).
    fn request(&mut self, line: &str) -> serde_json::Value {
        writeln!(self.writer, "{line}").unwrap();
        let mut response = String::new();
        self.reader.read_line(&mut response).expect("read response");
        serde_json::from_str(response.trim()).expect("response is JSONL")
    }

    /// Reads the next line within `timeout`, or `None` on timeout/EOF.
    fn read_event(&mut self, timeout: Duration) -> Option<serde_json::Value> {
        self.reader
            .get_ref()
            .set_read_timeout(Some(timeout))
            .unwrap();
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(line.trim()).ok(),
        }
    }
}

#[test]
fn subscribed_connection_receives_state_position_and_idle_events() {
    ensure_catalog();
    let dir = scratch("events");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let mut conn = ControlConn::connect(&socket);
    let ok = conn.request(
        r#"{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["state","position","error"]}"#,
    );
    assert_eq!(ok["type"], "ok");
    assert_eq!(ok["id"], "sub");
    assert_eq!(
        ok["result"]["events"],
        serde_json::json!(["state", "position", "error"])
    );

    // Take starts (via a separate client): the subscriber sees the recording
    // transition and a throttled stream of position events (the supervisor
    // and the record thread race, so the order of the first two events is not
    // fixed); events carry no id.
    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    let mut saw_state = false;
    let mut frames = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !saw_state {
        assert!(Instant::now() < deadline, "no state event arrived");
        let event = conn
            .read_event(Duration::from_secs(2))
            .expect("event during start");
        assert!(event.get("id").is_none(), "events carry no id");
        match event["type"].as_str() {
            Some("state") => {
                assert_eq!(event["state"], "recording");
                saw_state = true;
            }
            Some("position") => frames.push(event["frames"].as_u64().unwrap()),
            other => panic!("unexpected event type {other:?}: {event}"),
        }
    }

    // A ~1.1 s window of positions must contain between 10 and 30 events per
    // second (the daemon samples the session clock at ~20 Hz).
    let start = Instant::now();
    while Instant::now() - start < Duration::from_millis(1100) {
        match conn.read_event(Duration::from_millis(300)) {
            Some(event) => {
                assert_eq!(event["type"], "position", "unexpected event: {event}");
                frames.push(event["frames"].as_u64().unwrap());
            }
            None => break,
        }
    }
    let window = Instant::now() - start;
    let rate = frames.len() as f64 / window.as_secs_f64();
    assert!(
        (10.0..=30.0).contains(&rate),
        "position cadence must be 10-30 Hz, got {rate:.1} Hz ({:?} events in {:?})",
        frames.len(),
        window
    );
    assert!(frames.windows(2).all(|w| w[0] <= w[1]), "{frames:?}");
    assert!(frames[frames.len() - 1] > frames[0], "{frames:?}");

    // stop: the subscriber sees the idle transition (a position sampled just
    // before the stop request may land first, so drain until the state event).
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "no idle event arrived");
        let event = conn
            .read_event(Duration::from_secs(2))
            .expect("event after stop");
        if event["type"] == "state" && event["state"] == "idle" {
            break;
        }
        assert_eq!(event["type"], "position", "unexpected event: {event}");
    }

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unsubscribed_connection_receives_no_events() {
    ensure_catalog();
    let dir = scratch("noevents");
    write_inputs_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // A connection that never subscribes: its own requests round-trip, and
    // while a take runs (and a subscribed peer receives events) it gets none.
    let mut plain = ControlConn::connect(&socket);
    let mut subscribed = ControlConn::connect(&socket);
    subscribed.request(
        r#"{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["state","position"]}"#,
    );

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success());

    // The unsubscribed peer answers its own status request without any
    // event lines interleaved.
    let status = plain.request(r#"{"v":1,"id":"s","type":"request","cmd":"status"}"#);
    assert_eq!(status["type"], "ok");
    assert_eq!(status["result"]["state"], "recording");
    assert!(
        plain.read_event(Duration::from_millis(250)).is_none(),
        "unsubscribed connection must receive no events"
    );

    // Meanwhile an event peek confirms the stream flows to subscribers.
    let event = subscribed
        .read_event(Duration::from_secs(5))
        .expect("subscriber event");
    assert!(matches!(
        event["type"].as_str(),
        Some("state") | Some("position")
    ));

    // After stop the unsubscribed peer still sees nothing.
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success());
    assert!(
        plain.read_event(Duration::from_millis(250)).is_none(),
        "unsubscribed connection must receive no events"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn position_events_start_at_zero_during_count_off() {
    ensure_catalog();
    let dir = scratch("prepos");
    // One 0.5 s count-off bar at 480 bpm 4/4 = 24_000 frames of pre-roll.
    write_metronome_project(&dir, 1);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let mut conn = ControlConn::connect(&socket);
    conn.request(
        r#"{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["state","position"]}"#,
    );

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success());

    // The first position events are inside the count-off pre-roll: the
    // session clock counts pre-roll frames from 0, before any capture. The
    // recording state event may be interleaved by the supervisor race, so
    // collect until the first position arrives.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut first_frames = None;
    while first_frames.is_none() {
        assert!(Instant::now() < deadline, "no position event arrived");
        let event = conn
            .read_event(Duration::from_secs(2))
            .expect("event during start");
        match event["type"].as_str() {
            Some("position") => first_frames = event["frames"].as_u64(),
            // A count-off take announces `count-off` on record and `recording`
            // once the capture offset is reached; either may precede the
            // first position event.
            Some("state") => assert!(
                matches!(
                    event["state"].as_str(),
                    Some("count-off") | Some("recording")
                ),
                "unexpected state: {event}"
            ),
            other => panic!("unexpected event type {other:?}: {event}"),
        }
    }
    let first_frames = first_frames.unwrap();
    assert!(
        first_frames < 24_000,
        "first position must be in the pre-roll, got {first_frames}"
    );

    // The take then runs past the pre-roll: positions keep growing beyond the
    // 24_000-frame count-off window. The supervisor announces the count-off →
    // recording transition once when the offset is reached, so that state
    // event may interleave with the positions.
    let mut past_pre_roll = false;
    let mut last = first_frames;
    while Instant::now() < deadline {
        let Some(event) = conn.read_event(Duration::from_millis(400)) else {
            break;
        };
        if event["type"] == "state" {
            assert_eq!(event["state"], "recording", "unexpected: {event}");
            continue;
        }
        assert_eq!(event["type"], "position", "unexpected event: {event}");
        let frames = event["frames"].as_u64().unwrap();
        assert!(
            frames >= last,
            "positions must not go backwards: {last} -> {frames}"
        );
        last = frames;
        if frames >= 24_000 {
            past_pre_roll = true;
            break;
        }
    }
    assert!(
        past_pre_roll,
        "positions must pass the 24_000-frame pre-roll"
    );

    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success());
    // Drain any trailing position sampled before the stop, then the idle
    // state event must arrive.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "no idle event arrived");
        let event = conn
            .read_event(Duration::from_secs(2))
            .expect("event after stop");
        if event["type"] == "state" && event["state"] == "idle" {
            break;
        }
        assert_eq!(event["type"], "position", "unexpected event: {event}");
    }

    kill_int(&mut child);
    wait_exit(&mut child);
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
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "daemon";
