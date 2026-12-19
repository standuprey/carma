//! The host's session wire over a real socket pair: `serve_stream` driven
//! from the daemon's side of the midi seam. Covers the session semantics that
//! matter for stateful rendering — a repeated `session start` reloads a fresh
//! instrument (the move-restart contract), the remaining ring is carried back
//! per window and counts down to 0, and a format without a backend (VST3) is
//! refused by the host, which owns the format vocabulary the engine stopped
//! validating.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// Scratch project directory for one scenario; each test gets its own folder
/// so parallel runs never collide.
fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "carma_synth_session_{}_{}",
        label,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a project whose `instruments[]` registry points `id` at
/// `plugin_path` with the given `format`; `plugin` (the descriptor inside
/// the library) is added to the entry when present.
fn write_project(
    dir: &Path,
    id: &str,
    format: &str,
    plugin_path: &Path,
    plugin: Option<&str>,
) -> PathBuf {
    let project = dir.join("project.json");
    let plugin = plugin
        .map(|p| format!(", \"plugin\": \"{p}\""))
        .unwrap_or_default();
    std::fs::write(
        &project,
        format!(
            r#"{{
  "ports": {{ "inputs": [], "outputs": [] }},
  "instruments": [ {{ "id": "{id}", "format": "{format}", "path": "{}"{plugin} }} ]
}}"#,
            plugin_path.display()
        ),
    )
    .unwrap();
    project
}

/// The compiled plugin library of a `test-clap-*` workspace crate, found by
/// scanning the whole `target/debug` tree for the newest `lib<name>.so` (cargo
/// rebuilds dev-dependency cdylibs into `build/<crate>/<hash>/out/`, while a
/// possibly stale copy sits at `debug/lib<name>.so`).
fn plugin_library(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    // Climb to the target root: the directory that directly contains `debug`.
    let mut debug = exe.parent().expect("exe directory").to_path_buf();
    while !debug.file_name().is_some_and(|n| n == "debug") {
        if !debug.pop() {
            panic!("no target/debug above {}", exe.display());
        }
    }
    let want = format!("lib{name}.so");
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    let mut stack = vec![debug];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == want.as_str()) {
                if let Ok(meta) = std::fs::metadata(&path) {
                    let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                    if best.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
                        best = Some((path, mtime));
                    }
                }
            }
        }
    }
    best.map(|(p, _)| p)
        .unwrap_or_else(|| panic!("{want} not found under target/debug"))
}

/// The daemon side of one connection: `serve_stream` runs on the other end of
/// the socket pair. Requests are one JSON object per line, replies one per
/// line.
struct Host {
    conn: UnixStream,
    reader: BufReader<UnixStream>,
}

fn host(config: &Path) -> Host {
    let (daemon, host) = UnixStream::pair().expect("socket pair");
    let config = config.to_path_buf();
    std::thread::spawn(move || {
        let _ = synth::serve_stream(host, &config);
    });
    Host {
        reader: BufReader::new(daemon.try_clone().expect("clone")),
        conn: daemon,
    }
}

impl Host {
    fn send(&mut self, value: &serde_json::Value) -> serde_json::Value {
        let mut line = serde_json::to_string(value).expect("encode request");
        line.push('\n');
        self.conn.write_all(line.as_bytes()).expect("write request");
        let mut reply = String::new();
        self.reader.read_line(&mut reply).expect("read reply");
        serde_json::from_str(reply.trim()).expect("valid reply")
    }
}

fn start(id: &str) -> serde_json::Value {
    serde_json::json!({ "session": "start", "instrument": id, "sample_rate": 48000 })
}

/// The one-note window the state tests render: a note at frame 0 with a
/// 4800-frame gate inside a 4800-frame window.
fn note_window() -> serde_json::Value {
    windows(0, 4800, &[(0, 60, 100, 4800)])
}

fn windows(position: u64, frames: usize, notes: &[(u64, u8, u8, u64)]) -> serde_json::Value {
    let notes: Vec<serde_json::Value> = notes
        .iter()
        .map(|(start, pitch, velocity, gate)| {
            serde_json::json!({ "start": start, "pitch": pitch, "velocity": velocity, "gate": gate })
        })
        .collect();
    serde_json::json!({ "window": { "position": position, "frames": frames, "notes": notes } })
}

fn empty_window(position: u64, frames: usize) -> serde_json::Value {
    windows(position, frames, &[])
}

/// The one merged test-clap library copied to a `.clap` path (the tests
/// select the voice inside it by the registry's `plugin` field).
fn copy_library(dir: &Path, name: &str) -> PathBuf {
    let plugin = dir.join(name);
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    plugin
}

fn peak(audio: &[serde_json::Value]) -> f32 {
    audio
        .iter()
        .fold(0.0f32, |a, s| a.max(s.as_f64().unwrap().abs() as f32))
}

#[test]
fn a_repeated_session_start_reloads_a_fresh_instrument() {
    let dir = scratch("restart");
    let plugin = copy_library(&dir, "counter.clap");
    let config = write_project(
        &dir,
        "cnt",
        "clap",
        &plugin,
        Some("dev.carma.test-clap-counter"),
    );
    let mut h = host(&config);

    // The counter encodes its accumulated note-on count in its loudness: one
    // note at velocity 100 = peak 0.1 * 100/127.
    let ok = h.send(&start("cnt"));
    assert_eq!(ok, serde_json::json!({ "session": "ok" }));
    let first = h.send(&note_window());
    let first_peak = peak(first["audio"].as_array().unwrap());
    assert!(
        (first_peak - 0.1 * 100.0 / 127.0).abs() < 0.01,
        "one note must sound at the count-1 level, got {first_peak}"
    );

    // A repeated start for the same id now reloads the instrument (today it
    // used to no-op), so the pass restarts with a fresh instance: the same
    // note sounds at the count-1 level again, not at 2x.
    let ok = h.send(&start("cnt"));
    assert_eq!(ok, serde_json::json!({ "session": "ok" }));
    let again = h.send(&note_window());
    let again_peak = peak(again["audio"].as_array().unwrap());
    assert!(
        (again_peak - 0.1 * 100.0 / 127.0).abs() < 0.01,
        "a reloaded instrument must start at count 1, got {again_peak}"
    );

    drop(h);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_window_reply_carries_the_remaining_ring_and_it_counts_down_to_zero() {
    let dir = scratch("tail");
    let plugin = copy_library(&dir, "tail.clap");
    let config = write_project(
        &dir,
        "echo",
        "clap",
        &plugin,
        Some("dev.carma.test-clap-tail"),
    );
    let mut h = host(&config);

    assert_eq!(
        h.send(&start("echo")),
        serde_json::json!({ "session": "ok" })
    );
    // The note ends at frame 4799; with the 1 s delay its echo runs to
    // 52799, so after the note's own window the host reports 47999 frames of
    // ring left (the CLAP tail extension, exact to the frame).
    let note = h.send(&note_window());
    assert_eq!(
        note["tail"].as_u64().unwrap(),
        47999,
        "the tail report after the note's window must be the remaining echo"
    );
    assert!(
        peak(note["audio"].as_array().unwrap()) > 0.01,
        "the note must sound"
    );

    // Empty windows after the note stay silent for the whole 1 s delay — the
    // ring is reported but nothing is audible yet (only the note itself, not
    // the echo, has played out).
    let mut at = 4800u64;
    while at < 48000 {
        let w = h.send(&empty_window(at, 2400));
        assert_eq!(
            peak(w["audio"].as_array().unwrap()),
            0.0,
            "nothing rings before the 1 s echo (at {at})"
        );
        assert_eq!(
            w["tail"].as_u64().unwrap(),
            52799u64.saturating_sub(at + 2400),
            "the reported ring counts down through the silence"
        );
        at += 2400;
    }
    assert_eq!(at, 48000, "the silent span covers the whole 1 s delay");

    // The echo itself rings [48000, 52799), at half gain: its head window,
    // its tail window (the report hits 0 while the last frames are still
    // ringing), then silence.
    let echo1 = h.send(&empty_window(48000, 2400));
    assert_eq!(echo1["tail"].as_u64().unwrap(), 2399);
    assert!(
        peak(echo1["audio"].as_array().unwrap()) > 0.0,
        "the echo rings"
    );

    let echo2 = h.send(&empty_window(50400, 2400));
    assert_eq!(echo2["tail"].as_u64().unwrap(), 0);
    assert!(
        peak(echo2["audio"].as_array().unwrap()) > 0.0,
        "the echo's last frames ring"
    );

    let quiet = h.send(&empty_window(52800, 2400));
    assert_eq!(quiet["tail"].as_u64().unwrap(), 0);
    assert_eq!(
        peak(quiet["audio"].as_array().unwrap()),
        0.0,
        "the ring is over"
    );

    drop(h);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_registry_plugin_id_the_library_does_not_expose_refuses_the_session() {
    // A `plugin` name the library cannot satisfy is the same class of
    // configuration typo as an unknown instrument id: refuse the session
    // naming the culprit, never silently load another voice.
    let dir = scratch("plugin-miss");
    let plugin = copy_library(&dir, "tone.clap");
    let config = write_project(&dir, "tone", "clap", &plugin, Some("dev.carma.nope"));
    let mut h = host(&config);
    let reply = h.send(&start("tone"));
    assert_eq!(
        reply,
        serde_json::json!({ "session": "err", "error": format!("{} exposes no plugin named dev.carma.nope", plugin.display()) })
    );
    drop(h);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_unnamed_registry_entry_loads_the_library_s_first_descriptor() {
    // No `plugin` field: the first descriptor of the merged library is the
    // tone voice (the host's default), not silence and not another voice.
    let dir = scratch("default");
    let plugin = copy_library(&dir, "tone.clap");
    let config = write_project(&dir, "tone", "clap", &plugin, None);
    let mut h = host(&config);
    assert_eq!(
        h.send(&start("tone")),
        serde_json::json!({ "session": "ok" })
    );
    let note = h.send(&note_window());
    assert!(
        peak(note["audio"].as_array().unwrap()) > 0.01,
        "the default descriptor must sound"
    );
    drop(h);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_host_owns_the_format_vocabulary_and_refuses_a_backendless_format() {
    // The engine's plan accepts any `format` value now; the host is where a
    // format without a backend is refused, so a later VST3 entry needs no
    // engine or wire change to land.
    let dir = scratch("vst3");
    let config = write_project(&dir, "vst", "vst3", Path::new("plugins/vst.vst3"), None);
    let mut h = host(&config);
    let reply = h.send(&start("vst"));
    assert_eq!(
        reply,
        serde_json::json!({ "session": "err", "error": "instrument vst uses unsupported format vst3" })
    );
    drop(h);
    std::fs::remove_dir_all(&dir).ok();
}
