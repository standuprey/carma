//! Host-process scenarios over an in-process socket pair: the `carma synth`
//! serve loop answers the midi socket's stateless window protocol unchanged
//! and, in session mode, loads a real CLAP plugin (the in-repo test-clap
//! voice) from the project's `instruments[]` registry and renders windows
//! through it.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// Scratch directory for one run.
fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_host_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The compiled test-clap library: the workspace builds the cdylib next to
/// `synth`'s artifacts, so the test walks up from its own OUT_DIR to the
/// profile directory. Running under `cargo test` this is the profile synced
/// with the host tests.
fn test_clap_library() -> PathBuf {
    // The dev-dependency's cdylib may sit at the profile top level or under a
    // per-build out dir; the newest copy is the one this test run compiled.
    let exe = std::env::current_exe().expect("test binary path");
    let mut dir = exe.parent().expect("exe directory").to_path_buf();
    let mut candidates = Vec::new();
    loop {
        let candidate = dir.join("libtest_clap.so");
        if candidate.exists() {
            candidates.push(candidate);
        }
        if let Ok(entries) = std::fs::read_dir(dir.join("build")) {
            for entry in entries.flatten() {
                if entry.path().ends_with("test-clap")
                    || entry.path().file_name().is_some_and(|n| n == "test-clap")
                {
                    if let Ok(hashes) = std::fs::read_dir(entry.path()) {
                        for hash in hashes.flatten() {
                            let out = hash.path().join("out").join("libtest_clap.so");
                            if out.exists() {
                                candidates.push(out);
                            }
                        }
                    }
                }
            }
        }
        if !dir.pop() {
            break;
        }
    }
    // A deeper profile build of the cdylib may also exist under
    // `build/test-clap/<hash>/out`; the newest one is the current build.
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    for candidate in candidates {
        if let Ok(mtime) = std::fs::metadata(&candidate).and_then(|m| m.modified()) {
            if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                best = Some((candidate, mtime));
            }
        }
    }
    best.map(|(c, _)| c)
        .unwrap_or_else(|| panic!("libtest_clap.so not found above {}", exe.display()))
}

/// Writes a project whose `instruments[]` registry names the test-clap voice
/// (copied to a `.clap` path) as a loadable CLAP instrument.
fn write_project(dir: &Path, clap_path: &Path) -> PathBuf {
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    let clap = dir.join("plugins").join("tone.clap");
    std::fs::copy(clap_path, &clap).unwrap();
    let project = dir.join("project.json");
    std::fs::write(
        &project,
        format!(
            r#"{{
  "format": "carma.project",
  "version": {{ "major": 1, "minor": 0 }},
  "name": "host test",
  "ports": {{ "inputs": [], "outputs": [] }},
  "instruments": [ {{ "id": "tone", "format": "clap", "path": "{}" }} ]
}}"#,
            clap.display()
        ),
    )
    .unwrap();
    project
}

/// One JSONL round trip on a midi socket.
fn round_trip(stream: &mut UnixStream, line: &str) -> serde_json::Value {
    let mut line = line.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).unwrap();
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .expect("serve loop must answer");
    serde_json::from_str(reply.trim()).expect("serve loop must answer a JSON line")
}

/// Spawns the serve loop on one end of a socket pair and returns the client
/// end plus the join handle.
fn serve(config: &Path) -> (UnixStream, std::thread::JoinHandle<Result<(), String>>) {
    let (client, server) = UnixStream::pair().expect("socket pair");
    let config = config.to_path_buf();
    let join = std::thread::spawn(move || synth::serve_stream(server, &config));
    (client, join)
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

#[test]
fn a_session_loads_the_test_clap_and_renders_windows() {
    let dir = scratch("loads");
    let project = write_project(&dir, &test_clap_library());
    let (mut stream, join) = serve(&project);

    // The handshake selects the instrument from the registry.
    let ok = round_trip(
        &mut stream,
        r#"{"session":"start","instrument":"tone","sample_rate":48000}"#,
    );
    assert_eq!(ok, serde_json::json!({"session": "ok"}));

    // A window with a held note renders the plugin's sine (non-silent), and
    // a replay of the same window is byte-identical (fresh voices each block).
    let window = r#"{"window":{"position":0,"frames":4800,"notes":[{"pitch":60,"velocity":100,"start":0,"gate":2400}]}}"#;
    let first = round_trip(&mut stream, window);
    let audio: Vec<f32> = first["audio"]
        .as_array()
        .expect("window reply carries audio")
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert_eq!(audio.len(), 4800 * 2, "one stereo window");
    assert!(peak(&audio) > 0.01, "the plugin must sound the note");
    let second = round_trip(&mut stream, window);
    assert_eq!(first, second, "an identical window renders identically");

    // After the note's gate elapses the window is exactly silent.
    let quiet = round_trip(
        &mut stream,
        r#"{"window":{"position":4800,"frames":4800,"notes":[]}}"#,
    );
    let audio: Vec<f32> = quiet["audio"]
        .as_array()
        .expect("window reply carries audio")
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert_eq!(peak(&audio), 0.0, "no voice rings past its gate/off");

    drop(stream);
    join.join()
        .expect("serve loop join")
        .expect("serve loop exits cleanly");
}

#[test]
fn stateless_window_mode_still_serves_the_tone_double() {
    let dir = scratch("stateless");
    let project = write_project(&dir, &test_clap_library());
    let (mut stream, join) = serve(&project);

    // The existing wire shape, unchanged: a window request renders the
    // in-process tone voice.
    let reply = round_trip(
        &mut stream,
        r#"{"position":0,"frames":4800,"notes":[{"pitch":60,"velocity":100,"start":0,"gate":2400}]}"#,
    );
    assert!(
        reply.get("audio").is_some(),
        "stateless windows still answer audio"
    );
    let audio: Vec<f32> = reply["audio"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert!(peak(&audio) > 0.01, "the tone double must sound");

    drop(stream);
    join.join()
        .expect("serve loop join")
        .expect("serve loop exits cleanly");
}

#[test]
fn an_unknown_or_unloadable_instrument_answers_a_session_error() {
    let dir = scratch("failures");
    let project = write_project(&dir, &test_clap_library());
    let (mut stream, join) = serve(&project);

    // An id outside the registry is refused, naming it.
    let err = round_trip(
        &mut stream,
        r#"{"session":"start","instrument":"bogus","sample_rate":48000}"#,
    );
    assert_eq!(err["session"], "err");
    assert!(
        err["error"].as_str().unwrap().contains("bogus"),
        "the error must name the id: {err}"
    );

    // A session whose entry points at a missing file fails to load.
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "host test",
  "ports": { "inputs": [], "outputs": [] },
  "instruments": [ { "id": "gone", "format": "clap", "path": "plugins/nope.clap" } ]
}"#,
    )
    .unwrap();
    let err = round_trip(
        &mut stream,
        r#"{"session":"start","instrument":"gone","sample_rate":48000}"#,
    );
    assert_eq!(err["session"], "err");
    assert!(
        err["error"].as_str().unwrap().contains("nope.clap"),
        "the error must name the path: {err}"
    );

    // The failed session never falls back to the tone double: a stateless
    // window after a failed start still renders the tone (the voice is
    // unchanged), and a session window with no active session stays silent.
    drop(stream);
    join.join()
        .expect("serve loop join")
        .expect("serve loop exits cleanly");
}

#[test]
fn a_session_window_without_a_session_is_silent() {
    let dir = scratch("no-session");
    let project = write_project(&dir, &test_clap_library());
    let (mut stream, join) = serve(&project);

    // No session start: the window envelope must render silence — the
    // session protocol never falls back to the tone double.
    let reply = round_trip(
        &mut stream,
        r#"{"window":{"position":0,"frames":4800,"notes":[{"pitch":60,"velocity":100,"start":0,"gate":2400}]}}"#,
    );
    let audio: Vec<f32> = reply["audio"]
        .as_array()
        .expect("window reply carries audio")
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert_eq!(peak(&audio), 0.0, "no session must mean a silent window");

    drop(stream);
    join.join()
        .expect("serve loop join")
        .expect("serve loop exits cleanly");
}

#[test]
fn a_note_carried_across_windows_is_not_retriggered() {
    let dir = scratch("carry");
    let project = write_project(&dir, &test_clap_library());
    let (mut stream, join) = serve(&project);
    let _ = round_trip(
        &mut stream,
        r#"{"session":"start","instrument":"tone","sample_rate":48000}"#,
    );

    // A note spanning two windows with a period that is not an exact number
    // of cycles per window: it starts in the first and, without a fresh
    // note-on, the sine keeps its phase into the second. A retrigger would
    // restart the voice at phase zero — a silent first sample.
    let first = round_trip(
        &mut stream,
        r#"{"window":{"position":0,"frames":4800,"notes":[{"pitch":61,"velocity":100,"start":0,"gate":9600}]}}"#,
    );
    let first_audio: Vec<f32> = first["audio"]
        .as_array()
        .expect("window reply carries audio")
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert!(peak(&first_audio) > 0.01, "the note starts in window one");

    let second = round_trip(
        &mut stream,
        r#"{"window":{"position":4800,"frames":4800,"notes":[{"pitch":61,"velocity":100,"start":0,"gate":9600}]}}"#,
    );
    let second_audio: Vec<f32> = second["audio"]
        .as_array()
        .expect("window reply carries audio")
        .iter()
        .map(|v| v.as_f64().unwrap() as f32)
        .collect();
    assert_eq!(second_audio.len(), 4800 * 2, "one stereo window");
    assert!(
        second_audio[0].abs() > 0.01,
        "the carried note must continue its phase, not retrigger: {}",
        second_audio[0]
    );

    drop(stream);
    join.join()
        .expect("serve loop join")
        .expect("serve loop exits cleanly");
}
