//! Tone-double equivalence over a real socket pair: the same midi document
//! rendered three ways must be byte-identical — (a) directly through the
//! in-process `ToneInstrument` voice, (b) through the stateless window wire,
//! and (c) through a session on the test CLAP tone plugin loaded from the
//! project's `instruments[]` registry. The host path adds no corruption:
//! session rendering is the same voice the in-process double uses, only
//! hosted inside a CLAP plugin library.
//!
//! The document stays within the tone's granted voice count (a handful of
//! concurrent notes), so the in-process voice ceiling and the plugin's
//! on-event grant order agree, and it stretches a note across a window
//! boundary so a carried voice's phase and release tail must match the
//! double's absolute-math rendering.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use synth::{Instrument, TimedNote, ToneInstrument};

/// Scratch directory for one run.
fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_equiv_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The compiled test-clap library, found by walking up from this test binary
/// to the profile directory (the workspace builds the dev-dependency cdylib
/// there).
fn test_clap_library() -> PathBuf {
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

/// A project whose registry maps the tone id to the test-clap library (the
/// default first descriptor — this scenario pins that default).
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
  "name": "equivalence",
  "ports": {{ "inputs": [], "outputs": [] }},
  "instruments": [ {{ "id": "tone", "format": "clap", "path": "{}" }} ]
}}"#,
            clap.display()
        ),
    )
    .unwrap();
    project
}

/// One JSONL round trip on the midi socket.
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

/// Spawns the serve loop on one end of a socket pair; returns the client end.
fn serve(config: &Path) -> UnixStream {
    let (client, server) = UnixStream::pair().expect("socket pair");
    let config = config.to_path_buf();
    std::thread::spawn(move || {
        let _ = synth::serve_stream(server, &config);
    });
    client
}

/// The midi document under test, as (start, pitch, velocity, gate) note
/// tuples on the session timeline, rendered in 4800-frame windows. A note
/// spans window 0 into 1 (carried release), overlapping notes share window
/// 0, a note starts on window 2's first frame, and window 3 is silence.
const NOTES: &[(u64, u8, u8, u64)] = &[
    (0, 60, 100, 7200),
    (2400, 64, 80, 4800),
    (3600, 71, 60, 1200),
    (9600, 67, 127, 2400),
];
const WINDOW_FRAMES: usize = 4800;
/// Stereo interleave (the midi seam's channel count).
const STEREO: usize = 2;

fn note_json(note: &(u64, u8, u8, u64)) -> String {
    format!(
        r#"{{"start":{},"pitch":{},"velocity":{},"gate":{}}}"#,
        note.0, note.1, note.2, note.3
    )
}

/// A window's notes as `TimedNote` (the in-process shape).
fn timed_notes() -> Vec<TimedNote> {
    NOTES
        .iter()
        .map(|&(start, pitch, velocity, gate)| TimedNote {
            pitch,
            velocity,
            start,
            gate,
        })
        .collect()
}

/// Renders the document's window at `position` through the in-process
/// double, exactly as the engine would: every window sees the full note
/// list and the voice renders its own overlap.
/// Renders the document's window at `position` through the in-process
/// double, exactly as the engine would: every window sees the full note
/// list and the voice renders its own overlap.
fn render_double(position: u64, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * STEREO];
    let mut tone = ToneInstrument::new();
    tone.render(&timed_notes(), position, &mut out);
    out
}

#[test]
fn session_and_window_wire_output_byte_equal_the_in_process_double() {
    let dir = scratch("identity");
    let project = write_project(&dir, &test_clap_library());
    let mut stream = serve(&project);

    // The window-mode subject: the stateless window protocol, which the host
    // serves through the in-process double. It must carry that voice
    // unchanged.
    let mut window_audio: Vec<Vec<f32>> = Vec::new();
    for position in [0u64, 4800, 9600, 14400] {
        let notes = NOTES.iter().map(note_json).collect::<Vec<_>>().join(",");
        let reply = round_trip(
            &mut stream,
            &format!(r#"{{"position":{position},"frames":{WINDOW_FRAMES},"notes":[{notes}]}}"#),
        );
        let audio: Vec<f32> = reply["audio"]
            .as_array()
            .expect("window reply carries audio")
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        assert_eq!(audio.len(), WINDOW_FRAMES * STEREO, "one stereo window");
        window_audio.push(audio);
    }
    for (position, subject) in [0u64, 4800, 9600, 14400].into_iter().zip(&window_audio) {
        assert_byte_equal(
            subject,
            &render_double(position, WINDOW_FRAMES),
            position,
            "the stateless window path",
        );
    }

    // The session-mode subject: the test CLAP tone plugin, loaded as the
    // registry's first descriptor, fed the same document's windows in order.
    let ok = round_trip(
        &mut stream,
        r#"{"session":"start","instrument":"tone","sample_rate":48000}"#,
    );
    assert_eq!(ok, serde_json::json!({"session": "ok"}));
    let mut session_audio: Vec<Vec<f32>> = Vec::new();
    for position in [0u64, 4800, 9600, 14400] {
        let notes = NOTES.iter().map(note_json).collect::<Vec<_>>().join(",");
        let reply = round_trip(
            &mut stream,
            &format!(
                r#"{{"window":{{"position":{position},"frames":{WINDOW_FRAMES},"notes":[{notes}]}}}}"#
            ),
        );
        let audio: Vec<f32> = reply["audio"]
            .as_array()
            .expect("session window reply carries audio")
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect();
        session_audio.push(audio);
    }
    for (position, subject) in [0u64, 4800, 9600, 14400].into_iter().zip(&session_audio) {
        assert_byte_equal(
            subject,
            &render_double(position, WINDOW_FRAMES),
            position,
            "the session path",
        );
    }
    // The two wire modes agree with each other too.
    assert_eq!(session_audio, window_audio);
}

/// Asserts two windows are byte-identical, reporting the first differing
/// frame (and a small neighborhood) instead of dumping every sample.
fn assert_byte_equal(subject: &[f32], reference: &[f32], position: u64, path: &str) {
    let first = (0..subject.len().min(reference.len())).find(|&i| subject[i] != reference[i]);
    match first {
        None => assert_eq!(subject.len(), reference.len(), "{path} length at {position}"),
        Some(i) => panic!(
            "{path} diverges from the double at window {position}, frame {i}:\n  subject  {:?}\n  double   {:?}",
            &subject[i.saturating_sub(2)..(i + 3).min(subject.len())],
            &reference[i.saturating_sub(2)..(i + 3).min(reference.len())],
        ),
    }
}
