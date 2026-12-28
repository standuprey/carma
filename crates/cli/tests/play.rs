//! Command-boundary scenarios for `carma send play`: playback sessions over
//! the daemon's clip lines, the `playing` state/position events, the
//! play/record exclusivity, the fail-fast planning errors (missing source,
//! non-48k source, unresolved output route) and the take path mixing clips
//! with the metronome. Every scenario runs `carma` as a subprocess with
//! `CARMA_CAPTURE=fake`, so no PipeWire device or daemon is needed.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_play_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 48k stereo 24-bit WAV fixture of constant amplitude `value`,
/// `frames` long, at `path` (parent created on demand).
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

/// A 48k stereo 44-byte-header WAV with a custom sample rate and bit depth
/// for failure scenarios (the header is what `send play` validates).
fn write_wav_custom(path: &Path, rate: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body_len = 8 * 2 * 3;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2 * 3).to_le_bytes());
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    std::fs::write(path, bytes).unwrap();
}

/// The canonical clip project: ports.outputs `out-main` → "Fake Headphones",
/// one source, one track with one clip starting at `start_ticks` for
/// `length_ticks`, Master bus routed to `bus_port` (which must name an entry
/// in ports.outputs unless it is meant to fail resolution).
fn write_clip_project(dir: &Path, start_ticks: u64, length_ticks: u64, bus_port: &str) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "format": "carma.project",
  "version": {{ "major": 1, "minor": 0 }},
  "name": "play test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "ports": {{
    "outputs": [
      {{ "alias": "out-main" }},
      {{ "alias": "out-ghost" }}
    ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Clip",
      "channel": {{ "gain": {{ "id": "g-1", "value": 0.8 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {start_ticks} }},
          "length": {{ "audio": {length_ticks} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "{bus_port}" }} }} }}
  ]
}}"#
        ),
    )
    .unwrap();
}

/// A project with inputs and clips at once, for the play/record exclusivity
/// scenarios (both commands must plan successfully on their own).
fn write_inputs_and_clips_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "exclusive test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [
      { "alias": "in-stereo" }
    ],
    "outputs": [
      { "alias": "out-main" }
    ]
  },
  "sources": [ { "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 } ],
  "tracks": [
    {
      "id": "trk-1",
      "name": "Clip",
      "channel": { "gain": { "id": "g-1", "value": 0.8 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
    )
    .unwrap();
}

/// A project with the metronome enabled plus one clip, so a take mixes click
/// and clip into the (fake) sink while recording only the input.
fn write_metronome_clip_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "take mix test",
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [
      { "alias": "in-stereo" }
    ],
    "outputs": [
      { "alias": "out-main" }
    ]
  },
  "metronome": {
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": { "frequency_hz": 880, "gain": 0.8 },
    "other_beats": { "frequency_hz": 440, "gain": 0.6 },
    "output": { "port": "out-main" }
  },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 480.0 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 } ],
  "tracks": [
    {
      "id": "trk-1",
      "name": "Clip",
      "channel": { "gain": { "id": "g-1", "value": 0.8 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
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

/// The socket path the daemon computes for a scratch project: the project's
/// parent folder name under `<runtime>/carma/`.
fn socket_path(dir: &Path, runtime: &Path) -> PathBuf {
    let slug = dir.file_name().unwrap().to_str().unwrap();
    runtime.join("carma").join(format!("{slug}.sock"))
}

fn carma(dir: &Path, runtime: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", runtime)
        .output()
        .expect("carma must run")
}

fn status_value(dir: &Path, runtime: &Path) -> serde_json::Value {
    let out = carma(dir, runtime, &["status"]);
    assert!(
        out.status.success(),
        "status must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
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

#[test]
fn send_play_plays_and_stop_reports_the_position_and_idle() {
    ensure_catalog();
    let dir = scratch("roundtrip");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // `send play` reports the resolved clip line count.
    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "send play must exit 0: {}",
        String::from_utf8_lossy(&play.stderr)
    );
    let play_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&play.stdout).trim()).unwrap();
    assert_eq!(play_json, serde_json::json!({"lines": 1}));

    // status reports playing with a growing position and no take path.
    let s1 = status_value(&dir, &runtime);
    assert_eq!(s1["state"], "playing");
    assert_eq!(s1["take"], serde_json::Value::Null);
    let p1 = s1["position"].as_u64().expect("position is a frame count");
    std::thread::sleep(Duration::from_millis(250));
    let s2 = status_value(&dir, &runtime);
    let p2 = s2["position"].as_u64().expect("position is a frame count");
    assert!(p2 > p1, "position must grow while playing: {p1} -> {p2}");

    // A second play while playing is refused with the exact message.
    let dup = carma(&dir, &runtime, &["send", "play"]);
    assert!(!dup.status.success(), "second play must be refused");
    let dup_err = String::from_utf8_lossy(&dup.stderr);
    assert!(
        dup_err.contains("already playing"),
        "refusal must name the active session: {dup_err}"
    );

    // stop ends the session and reports where the session clock stopped.
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        stop.status.success(),
        "send stop must exit 0: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let stop_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&stop.stdout).trim()).unwrap();
    let position = stop_json["position"]
        .as_u64()
        .expect("playback stop reports the position");
    assert!(
        position > 1000,
        "playback must have advanced, got {position}"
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
fn send_pause_freezes_position_and_send_play_resumes_it() {
    ensure_catalog();
    let dir = scratch("pause");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(play.status.success(), "{play:?}");

    // Position advances while playing.
    let s1 = status_value(&dir, &runtime);
    assert_eq!(s1["state"], "playing");
    let p1 = s1["position"].as_u64().unwrap();
    std::thread::sleep(Duration::from_millis(250));
    let s2 = status_value(&dir, &runtime);
    assert!(s2["position"].as_u64().unwrap() > p1);

    // send pause freezes position and flips the state.
    let pause = carma(&dir, &runtime, &["send", "pause"]);
    assert!(pause.status.success(), "{pause:?}");
    std::thread::sleep(Duration::from_millis(250));
    let frozen = status_value(&dir, &runtime);
    assert_eq!(frozen["state"], "paused");
    let pf = frozen["position"].as_u64().unwrap();

    // A second pause is a no-op: still paused, same position.
    let pause2 = carma(&dir, &runtime, &["send", "pause"]);
    assert!(pause2.status.success(), "{pause2:?}");
    let frozen2 = status_value(&dir, &runtime);
    assert_eq!(frozen2["state"], "paused");
    assert_eq!(frozen2["position"].as_u64().unwrap(), pf);

    // send play resumes: state playing again, position continues from the
    // frozen value (a couple of subprocess round-trips elapse real audio time,
    // so it only ever grows from, never jumps past, the frozen position).
    let resume = carma(&dir, &runtime, &["send", "play"]);
    assert!(resume.status.success(), "{resume:?}");
    let r0 = status_value(&dir, &runtime);
    assert_eq!(r0["state"], "playing");
    assert!(r0["position"].as_u64().unwrap() >= pf);
    std::thread::sleep(Duration::from_millis(250));
    let r2 = status_value(&dir, &runtime);
    assert!(
        r2["position"].as_u64().unwrap() > pf,
        "resume must continue"
    );
    assert_eq!(r2["state"], "playing");

    // send pause while a take runs / while idle is refused, but stop works
    // from a paused session.
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "{stop:?}");
    let idle_pause = carma(&dir, &runtime, &["send", "pause"]);
    assert!(
        !idle_pause.status.success(),
        "pause while idle must be refused"
    );
    assert!(
        String::from_utf8_lossy(&idle_pause.stderr).contains("not playing"),
        "refusal must name the idle state"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_play_a_missing_source_file_fails_before_the_session_starts() {
    ensure_catalog();
    let dir = scratch("missingsrc");
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        !out.status.success(),
        "play with a missing source file must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cannot open source file"),
        "must name the missing file: {stderr}"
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
fn send_play_a_non_48k_source_fails_and_points_at_carma_import() {
    ensure_catalog();
    let dir = scratch("resample");
    // Sessions play on the 48 kHz timeline only: a stale 44.1 kHz file fails
    // fast, and the error tells the user the conversion happens through
    // `carma import`, never at session start.
    write_wav_custom(&dir.join("media/tone.wav"), 44_100);
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(!out.status.success(), "play with a 44.1k source must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("sample rate 44100 is not 48000"),
        "must name the rate: {stderr}"
    );
    assert!(
        stderr.contains("carma import"),
        "must point at the import command: {stderr}"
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
fn send_play_a_zero_line_project_plays_silently_and_stops_cleanly() {
    ensure_catalog();
    let dir = scratch("zerolines");
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "silent",
  "ports": { "inputs": [], "outputs": [] }
}"#,
    )
    .unwrap();
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        play.status.success(),
        "a zero-line project must play: {}",
        String::from_utf8_lossy(&play.stderr)
    );
    let play_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&play.stdout).trim()).unwrap();
    assert_eq!(play_json, serde_json::json!({"lines": 0}));

    // The session still runs (position grows) even though nothing renders.
    let s1 = status_value(&dir, &runtime);
    assert_eq!(s1["state"], "playing");
    std::thread::sleep(Duration::from_millis(200));
    let s2 = status_value(&dir, &runtime);
    assert!(
        s2["position"].as_u64().unwrap() > s1["position"].as_u64().unwrap(),
        "position must grow in a silent session"
    );

    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        stop.status.success(),
        "send stop must exit 0: {}",
        String::from_utf8_lossy(&stop.stderr)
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
fn send_play_an_unresolved_output_route_fails() {
    ensure_catalog();
    let dir = scratch("unresolved");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    // A bus port id that names no ports.outputs entry.
    write_clip_project(&dir, 0, 282_240_000, "no-such-port");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        !out.status.success(),
        "an unresolved output route must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("clip output port \"no-such-port\" is missing")
            && stderr.contains("fake-headphones"),
        "must name the missing alias and live candidates: {stderr}"
    );
    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    // And a port whose device no surface answers fails with the documented
    // "no playback device" error.
    write_clip_project(&dir, 0, 282_240_000, "out-ghost");
    let out = carma(&dir, &runtime, &["send", "play"]);
    assert!(!out.status.success(), "a routed ghost device must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("missing binding for output alias \"out-ghost\"")
            && stderr.contains("fake-headphones")
            && stderr.contains("fake-speakers"),
        "must name the unbound alias and live candidates: {stderr}"
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn play_and_record_are_mutually_exclusive_sessions() {
    ensure_catalog();
    let dir = scratch("exclusive");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_inputs_and_clips_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    // Play first: record is refused with "already playing".
    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(play.status.success(), "send play must exit 0");
    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(
        !rec.status.success(),
        "record while playing must be refused"
    );
    let rec_err = String::from_utf8_lossy(&rec.stderr);
    assert!(
        rec_err.contains("already playing"),
        "record while playing must say already playing: {rec_err}"
    );
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");

    // Record first: play is refused with "already recording".
    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(
        !play.status.success(),
        "play while recording must be refused"
    );
    let play_err = String::from_utf8_lossy(&play.stderr);
    assert!(
        play_err.contains("already recording"),
        "play while recording must say already recording: {play_err}"
    );
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");

    assert_eq!(
        status_value(&dir, &runtime),
        serde_json::json!({"state": "idle", "position": 0, "take": null})
    );

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn send_stop_while_idle_errors_not_recording_or_playing() {
    ensure_catalog();
    let dir = scratch("idlestop");
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let out = carma(&dir, &runtime, &["send", "stop"]);
    assert!(
        !out.status.success(),
        "stop without a session must be refused"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not recording or playing"),
        "refusal must say nothing is running: {stderr}"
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
fn take_with_metronome_and_clip_keeps_the_wav_pure_input() {
    ensure_catalog();
    let dir = scratch("takemix");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_metronome_clip_project(&dir);
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let rec = carma(&dir, &runtime, &["send", "record"]);
    assert!(rec.status.success(), "send record must exit 0");
    let rec_json: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&rec.stdout).trim()).unwrap();
    let _out_path = rec_json["out"].as_str().expect("record result carries out");
    std::thread::sleep(Duration::from_millis(500));
    let stop = carma(&dir, &runtime, &["send", "stop"]);
    assert!(stop.status.success(), "send stop must exit 0");

    // The take's WAV holds only the captured 1 kHz input: the clip and the
    // click go to the output sink and must never leak into the recording.
    let samples = wav_samples(&source_audio_file(&dir));
    assert!(samples.len() > 1000, "take must capture frames");
    for (f, samp) in samples.iter().enumerate() {
        let frame = (f / 2) as f64;
        let expected = (2.0 * std::f64::consts::PI * 1000.0 * frame / 48_000.0).sin() as f32;
        assert!(
            (samp - expected).abs() < 1e-3,
            "frame {f} deviates from pure input (clip or click leaked?)"
        );
    }

    kill_int(&mut child);
    wait_exit(&mut child);
    std::fs::remove_dir_all(&dir).ok();
}

/// A persistent control connection: writer for requests, reader for responses
/// and events.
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

    fn request(&mut self, line: &str) -> serde_json::Value {
        writeln!(self.writer, "{line}").unwrap();
        let mut response = String::new();
        self.reader.read_line(&mut response).expect("read response");
        serde_json::from_str(response.trim()).expect("response is JSONL")
    }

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
fn subscribers_receive_state_position_and_idle_events_during_playback() {
    ensure_catalog();
    let dir = scratch("events");
    write_wav24_stereo(&dir.join("media/tone.wav"), 48_000, 0.25);
    write_clip_project(&dir, 0, 282_240_000, "out-main");
    let runtime = dir.join("runtime");
    let socket = socket_path(&dir, &runtime);
    let mut child = spawn_daemon(&dir, &runtime);
    wait_for_socket(&socket);

    let mut conn = ControlConn::connect(&socket);
    let ok = conn.request(
        r#"{"v":1,"id":"sub","type":"request","cmd":"subscribe","events":["state","position"]}"#,
    );
    assert_eq!(ok["type"], "ok");

    let play = carma(&dir, &runtime, &["send", "play"]);
    assert!(play.status.success(), "send play must exit 0");

    // The subscriber sees the playing transition and a stream of growing
    // position frames (the supervisor races the session start, so state may
    // arrive before or after the first position).
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut frames = Vec::new();
    let mut saw_playing = false;
    while !saw_playing || frames.is_empty() {
        assert!(Instant::now() < deadline, "no playback events arrived");
        let event = conn
            .read_event(Duration::from_secs(2))
            .expect("event during playback");
        assert!(event.get("id").is_none(), "events carry no id");
        match event["type"].as_str() {
            Some("state") => {
                assert_eq!(event["state"], "playing");
                saw_playing = true;
            }
            Some("position") => frames.push(event["frames"].as_u64().unwrap()),
            other => panic!("unexpected event type {other:?}: {event}"),
        }
    }
    assert!(
        frames.windows(2).all(|w| w[0] <= w[1]),
        "positions must not go backwards: {frames:?}"
    );
    assert!(frames[frames.len() - 1] > 0, "{frames:?}");

    // stop: the idle transition arrives (a position sampled just before the
    // stop may land first, so drain until the state event).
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
const LABEL: &str = "play";
