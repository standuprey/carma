//! The midi seam's transport-twin scenarios: midi lines render through a host
//! process (here an in-process serve loop / a controllable fake host over the
//! bound socket), a dead host leaves lines silent with one `error`
//! announcement and a reconnect serves again, instrument-bound lines open a
//! plugin session and a refused instrument is silent — never a fallback to
//! the tone double — while fake runs stay on the in-process double without
//! touching a socket.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use audio_io::{midi_instrument, midi_socket_path, MidiLink};
use synth::{Instrument, TimedNote};

/// Scratch project directory for one scenario; its folder name becomes the
/// socket slug so parallel tests never collide.
fn project(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_twin_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a project whose registry points `id` at `plugin_path`, naming the
/// descriptor inside the library when `plugin` is given (the merged test
/// library holds every voice, so the twin scenarios select by name).
fn write_instrument_project(
    dir: &Path,
    id: &str,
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
  "format": "carma.project",
  "version": {{ "major": 1, "minor": 0 }},
  "name": "twin test",
  "ports": {{ "inputs": [], "outputs": [] }},
  "instruments": [ {{ "id": "{id}", "format": "clap", "path": "{}"{plugin} }} ]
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

/// Convenience for the tone library used by the older scenarios.
fn test_clap_library() -> PathBuf {
    plugin_library("test_clap")
}

/// A controllable host over the bound midi socket: answers every window with
/// a loud tone and every session start with `ok` (or the given refusal).
/// `stop` ends it within one read timeout, dropping its connection.
fn fake_host(
    socket: &Path,
    stop: Arc<AtomicBool>,
    session_error: Option<String>,
) -> std::thread::JoinHandle<()> {
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let mut conn = UnixStream::connect(&socket).expect("host connects");
        let _ = conn.set_read_timeout(Some(Duration::from_millis(50)));
        let mut reader = BufReader::new(conn.try_clone().expect("clone the host stream"));
        loop {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => return,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Ok(_) => {}
            }
            let trimmed = line.trim().to_string();
            if trimmed.contains("\"session\":\"start\"") {
                let reply = match &session_error {
                    Some(error) => serde_json::json!({ "session": "err", "error": error }),
                    None => serde_json::json!({ "session": "ok" }),
                };
                writeln!(conn, "{}", serde_json::to_string(&reply).unwrap()).ok();
            } else {
                let value: serde_json::Value =
                    serde_json::from_str(&trimmed).unwrap_or(serde_json::Value::Null);
                let frames = value["window"]["frames"]
                    .as_u64()
                    .or_else(|| value["frames"].as_u64())
                    .unwrap_or(0);
                let audio = vec![0.5f64; frames as usize * 2];
                let reply = serde_json::json!({ "audio": audio });
                writeln!(conn, "{}", serde_json::to_string(&reply).unwrap()).ok();
            }
        }
    })
}

/// The host side of a real session: connects to the bound midi socket and
/// serves it with `synth::serve_stream`.
fn real_host(config: &Path) -> std::thread::JoinHandle<()> {
    let config = config.to_path_buf();
    std::thread::spawn(move || {
        let socket = midi_socket_path(&config).expect("midi socket path");
        let conn = UnixStream::connect(&socket).expect("host connects");
        let _ = synth::serve_stream(conn, &config);
    })
}

fn render(instrument: &mut Box<dyn Instrument>, start: u64, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames * 2];
    let notes = [TimedNote {
        pitch: 60,
        velocity: 100,
        start,
        gate: 2400,
    }];
    instrument.render(&notes, 0, &mut out);
    out
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, s| a.max(s.abs()))
}

/// Renders windows until the host answers loudly, then returns the samples.
/// The spawned host may take a moment to connect to the bound socket.
fn render_until_audible(instrument: &mut Box<dyn Instrument>, timeout: Duration) -> Vec<f32> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let samples = render(instrument, 0, 4800);
        if peak(&samples) > 0.01 {
            return samples;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer a window in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_fake_run_stays_on_the_tone_double_even_with_an_instrument_id() {
    let mut tone = midi_instrument(None, Some("ivory"));
    let samples = render(&mut tone, 0, 4800);
    assert!(
        peak(&samples) > 0.01,
        "a fake run must sound the tone double, id or not"
    );
}

#[test]
fn the_session_twin_renders_through_a_real_host_and_a_refused_instrument_is_silent() {
    let dir = project("session");
    let plugin = dir.join("tone.clap");
    std::fs::copy(test_clap_library(), &plugin).unwrap();
    let config = write_instrument_project(&dir, "ivory", &plugin, None);
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let host = real_host(&config);

    // The bound line opens a session and renders through the plugin.
    let mut instrument = midi_instrument(Some(link.clone()), Some("ivory"));
    let samples = render_until_audible(&mut instrument, Duration::from_secs(5));
    let _ = samples;

    // A line whose instrument the host refuses is silent, never the tone.
    // The twin must drop before the host can see its connection close.
    drop(instrument);
    drop(link);
    host.join().unwrap();

    let dir2 = project("refused");
    let config2 = write_instrument_project(&dir2, "gone", Path::new("plugins/nope.clap"), None);
    let link2 = MidiLink::bind(&config2).expect("bind the midi socket");
    let host2 = real_host(&config2);
    let mut refused = midi_instrument(Some(link2.clone()), Some("gone"));
    // Keep rendering until the host is up and has refused the session; the
    // refusal is the announcement naming the instrument, and every window
    // stays silent (never the tone double).
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let announce = loop {
        let samples = render(&mut refused, 0, 4800);
        assert_eq!(
            peak(&samples),
            0.0,
            "a refused instrument must render silence, not the tone double"
        );
        if let Some(announce) = link2.consume_announce() {
            if announce.contains("nope.clap") {
                break announce;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must refuse the session in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        announce.contains("nope.clap"),
        "the announcement must name the unloadable plugin: {announce}"
    );
    // The refusal is announced once per episode.
    render(&mut refused, 0, 4800);
    assert_eq!(
        link2.consume_announce(),
        None,
        "no second announcement for the same refusal episode"
    );
    drop(refused);
    drop(link2);
    host2.join().unwrap();
}

#[test]
fn a_refused_instrument_is_parked_not_respawned_and_a_restart_retries_it() {
    let dir = project("park");
    let config = write_instrument_project(&dir, "gone", Path::new("plugins/nope.clap"), None);
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let host = real_host(&config);
    let mut refused = midi_instrument(Some(link.clone()), Some("gone"));

    // Wait for the host to connect and refuse the session start (earlier
    // renders may announce an absent synth while the host thread still
    // connects); every window renders silence — never the tone double.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let announce = loop {
        let samples = render(&mut refused, 0, 4800);
        assert_eq!(
            peak(&samples),
            0.0,
            "a refused instrument must render silence, not the tone double"
        );
        if let Some(announce) = link.consume_announce() {
            if announce.contains("nope.clap") {
                break announce;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must refuse the session in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        announce.contains("nope.clap"),
        "the announcement must name the unloadable plugin: {announce}"
    );

    // The park is not the old dead-host cycle: the connection stays up (the
    // synth process does not exit and get respawned on the next window), so
    // the host keeps serving after more refused render attempts.
    render(&mut refused, 0, 4800);
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !host.is_finished(),
        "a parked refusal must not drop the host connection"
    );
    assert_eq!(
        link.consume_announce(),
        None,
        "no second announcement while the refusal is parked"
    );

    // A move-restart retries the refused instrument (one fresh selection);
    // the host refuses again, so the line stays silent and the park holds.
    link.restart_sessions();
    render(&mut refused, 0, 4800);
    assert_eq!(peak(&(render(&mut refused, 0, 4800))), 0.0);
    assert_eq!(
        link.consume_announce(),
        None,
        "a re-refusal must not re-announce within the same episode"
    );

    drop(refused);
    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_dead_host_silences_lines_once_and_a_reconnect_serves_again() {
    let dir = project("dead");
    let config = write_instrument_project(&dir, "leave-unused", Path::new("ignored.clap"), None);
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let socket = midi_socket_path(&config).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let host = fake_host(&socket, Arc::clone(&stop), None);

    // Stateless twin: render through the host (loud), then the host dies.
    let mut instrument = midi_instrument(Some(link.clone()), None);
    let _ = render_until_audible(&mut instrument, Duration::from_secs(5));
    assert_eq!(
        link.consume_announce(),
        None,
        "no error while the host lives"
    );

    stop.store(true, Ordering::Release);
    host.join().unwrap();
    std::thread::sleep(Duration::from_millis(50)); // let the socket close

    let samples = render(&mut instrument, 0, 4800);
    assert_eq!(peak(&samples), 0.0, "a dead host leaves the line silent");
    let announce = link.consume_announce().expect("a dead host announces once");
    assert!(
        announce.contains("synth"),
        "the announcement must name the dead synth: {announce}"
    );
    assert_eq!(
        link.consume_announce(),
        None,
        "the silence episode announces exactly once"
    );

    // A reconnected host serves again without a second error.
    let stop2 = Arc::new(AtomicBool::new(false));
    let host2 = fake_host(&socket, Arc::clone(&stop2), None);
    let _ = render_until_audible(&mut instrument, Duration::from_secs(5));
    assert_eq!(
        link.consume_announce(),
        None,
        "a live reconnection must not error"
    );
    stop2.store(true, Ordering::Release);
    host2.join().unwrap();
    drop(link);
    drop(instrument);
}

/// Feeds the one fixed note-on window the counter scenarios use; every feed
/// re-fires the note-on, so the counter's observable count grows by one.
fn counter_render(instrument: &mut Box<dyn Instrument>, position: u64) -> Vec<f32> {
    let mut out = vec![0.0f32; 4800 * 2];
    let notes = [TimedNote {
        pitch: 60,
        velocity: 100,
        start: 0,
        gate: 4800,
    }];
    instrument.render(&notes, position, &mut out);
    out
}

/// The tail instrument's expected count-1 peak: count 1 of 10 at velocity 100.
fn count_one_peak() -> f32 {
    0.1 * 100.0 / 127.0
}

/// Renders one window of a single note (in `out`) through `instrument`,
/// returning the peak. The gate is open-ended when `gate` is `None`.
fn render_one(
    instrument: &mut Box<dyn Instrument>,
    position: u64,
    start: u64,
    gate: Option<u64>,
    out: &mut [f32],
) -> f32 {
    let notes = [TimedNote {
        pitch: 60,
        velocity: 100,
        start,
        gate: gate.unwrap_or(u64::MAX),
    }];
    instrument.render(&notes, position, out);
    peak(out)
}

/// A held (never-released) voice leaks across renderers on the same link
/// unless the pass is restarted: the session reloads the instrument fresh,
/// exactly the boundary the daemon must draw between a take and a play.
#[test]
fn a_stuck_voice_leaks_into_a_new_renderer_until_the_session_restarts() {
    let dir = project("leak");
    let plugin = dir.join("tail.clap");
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let config =
        write_instrument_project(&dir, "echo", &plugin, Some("dev.carma.test-clap-tail"));
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let host = real_host(&config);

    // Renderer A: a note that never releases (the no-keyup take's pending
    // note). The voice is granted and stays open in the host session.
    let mut a = midi_instrument(Some(link.clone()), Some("echo"));
    let mut out = vec![0.0f32; 4800 * 2];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while render_one(&mut a, 0, 500, None, &mut out) < 0.01 {
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(peak(&out) > 0.01, "the stuck note must sound");
    drop(a);

    // Renderer B on the same link, no restart: the stuck voice rings in the
    // first empty window — the leak a restartless take-to-play would hear.
    let mut b = midi_instrument(Some(link.clone()), Some("echo"));
    let mut probe = vec![0.0f32; 4800 * 2];
    b.render(&[], 0, &mut probe);
    assert!(
        peak(&probe) > 0.0,
        "without a restart the held voice must leak into the new renderer"
    );
    drop(b);

    // After a restart the same probe is silent — the pass boundary cleared
    // the stuck state.
    link.restart_sessions();
    let mut c = midi_instrument(Some(link.clone()), Some("echo"));
    let mut probe = vec![0.0f32; 4800 * 2];
    c.render(&[], 0, &mut probe);
    assert_eq!(peak(&probe), 0.0, "the restart must clear the stuck voice");
    // And a fresh short note still sounds at its own window.
    let mut out = vec![0.0f32; 4800 * 2];
    assert!(
        render_one(&mut c, 0, 500, Some(4800), &mut out) > 0.01,
        "a fresh note must sound after the restart"
    );
    drop(c);

    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_move_restart_resets_the_stateful_session_to_a_fresh_instance() {
    let dir = project("restart");
    let plugin = dir.join("counter.clap");
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let config =
        write_instrument_project(&dir, "cnt", &plugin, Some("dev.carma.test-clap-counter"));
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let host = real_host(&config);

    let mut instrument = midi_instrument(Some(link.clone()), Some("cnt"));
    // Wait for the host and the first fed note; the counter encodes its
    // cumulative note-on count in the loudness, so the level reveals the
    // session state.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let first = loop {
        let samples = counter_render(&mut instrument, 0);
        let p = peak(&samples);
        if p > 0.05 {
            break p;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer the counter in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        (first - count_one_peak()).abs() < 0.01,
        "one fed note must sound at the count-1 level, got {first}"
    );
    // The same window again counts 2: the session keeps its memory.
    let second = peak(&counter_render(&mut instrument, 0));
    assert!(
        (second - 2.0 * count_one_peak()).abs() < 0.02,
        "a kept session must count to 2, got {second}"
    );

    // A move-restart (the engine's jump_playback arming the link) reloads the
    // instrument: the pass restarts fresh from the count-1 level.
    link.restart_sessions();
    let after = peak(&counter_render(&mut instrument, 0));
    assert!(
        (after - count_one_peak()).abs() < 0.01,
        "a restart must reset the count to 1, got {after}"
    );

    drop(instrument);
    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_transport_line_reports_the_remaining_ring_and_it_count_down_to_silence() {
    let dir = project("tail");
    let plugin = dir.join("tail.clap");
    std::fs::copy(plugin_library("test_clap"), &plugin).unwrap();
    let config = write_instrument_project(&dir, "echo", &plugin, Some("dev.carma.test-clap-tail"));
    let link = MidiLink::bind(&config).expect("bind the midi socket");
    let host = real_host(&config);

    let mut instrument = midi_instrument(Some(link.clone()), Some("echo"));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let note = loop {
        let mut out = vec![0.0f32; 4800 * 2];
        let notes = [TimedNote {
            pitch: 60,
            velocity: 100,
            start: 0,
            gate: 4800,
        }];
        instrument.render(&notes, 0, &mut out);
        if peak(&out) > 0.01 {
            break out;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the host must answer the tail instrument in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(peak(&note) > 0.01, "the note must sound");
    // With the 1 s echo delay the ring runs to frame 52799; the note's own
    // window leaves 47999 frames, reported by the seam exactly.
    assert_eq!(
        instrument.remaining_tail(),
        47999,
        "the seam must report the remaining ring after the note's window"
    );

    // Empty windows after the note stay silent for the whole 1 s delay — the
    // seam keeps reporting the shrinking ring, but nothing is audible yet.
    let mut at = 4800u64;
    while at < 48000 {
        let mut out = vec![0.0f32; 2400 * 2];
        instrument.render(&[], at, &mut out);
        assert_eq!(
            peak(&out),
            0.0,
            "nothing rings before the 1 s echo (at {at})"
        );
        assert_eq!(
            instrument.remaining_tail(),
            52799u64.saturating_sub(at + 2400),
            "the reported ring counts down through the silence"
        );
        at += 2400;
    }
    assert_eq!(at, 48000, "the silent span covers the whole 1 s delay");

    // The echo itself rings [48000, 52799): its head window, its tail window
    // (the report hits 0 while the last frames are still ringing), then
    // silence.
    let mut echo = vec![0.0f32; 2400 * 2];
    instrument.render(&[], 48000, &mut echo);
    assert_eq!(instrument.remaining_tail(), 2399);
    assert!(peak(&echo) > 0.0, "the echo rings");
    let mut echo = vec![0.0f32; 2400 * 2];
    instrument.render(&[], 50400, &mut echo);
    assert_eq!(instrument.remaining_tail(), 0);
    assert!(peak(&echo) > 0.0, "the echo's last frames ring");
    let mut quiet = vec![0.0f32; 2400 * 2];
    instrument.render(&[], 52800, &mut quiet);
    assert_eq!(instrument.remaining_tail(), 0);
    assert_eq!(peak(&quiet), 0.0, "the ring is over");

    drop(instrument);
    drop(link);
    host.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}
