//! Command-boundary scenarios for `carma metronome`: a standalone command that
//! plays the metronome click to the project's resolved `metronome.output.port`
//! output with no recording, until Ctrl-C or `--bars` whole bars. Every
//! scenario runs `carma` as a subprocess with `CARMA_CAPTURE=fake`, so no
//! PipeWire device or daemon is needed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_mtr_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A project routed to a fake-routable output ("Fake Headphones") with a fast
/// tempo (480 bpm) so one bar's clicks finish in well under a second.
fn project_metronome(dir: &Path, output_port_id: &str, enabled: bool) {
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
    "enabled": {enabled},
    "count_off_bars": 0,
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "{output_port_id}"}}
  }},
  "tempo": [{{"at": {{"beats": 0}}, "bpm": 480.0}}],
  "meter": [{{"at": {{"beats": 0}}, "numerator": 4, "denominator": 4}}]
}}"#
        ),
    )
    .unwrap();
}

#[test]
fn metronome_without_project_fails_fast() {
    ensure_catalog();
    let dir = scratch("noproj");
    let out = carma(&dir, &["metronome"]);
    assert!(
        !out.status.success(),
        "metronome outside a project must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not a project"),
        "must report the missing project, got: {stderr}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_bars_plays_clicks_and_exits() {
    ensure_catalog();
    let dir = scratch("bars");
    project_metronome(&dir, "out-main", true);
    let started = Instant::now();
    let out = carma(&dir, &["metronome", "--bars", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "metronome must exit 0\n{stdout}");
    // One 4/4 bar = exactly one downbeat and three other-beats: one `|` and
    // three `.`. A bars-limited run must not overshoot into the next bar's
    // downbeat (which would print a second `|`).
    assert_eq!(stdout.matches('|').count(), 1, "got: {stdout}");
    assert_eq!(stdout.matches('.').count(), 3, "got: {stdout}");
    // One bar at 480 bpm is ~125 ms; the run must end promptly, not hang.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a one-bar --bars run must exit on its own"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_plays_even_when_the_project_disables_it() {
    ensure_catalog();
    let dir = scratch("disabled");
    // `metronome.enabled:false` must not silence the standalone command: it is
    // a route check, so it still clicks (with the built-in tone fallback).
    project_metronome(&dir, "out-main", false);
    let out = carma(&dir, &["metronome", "--bars", "1"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "disabled-config metronome must still play\n{stdout}"
    );
    assert!(
        stdout.contains('.') && stdout.contains('|'),
        "a forced-on metronome must still print beats, got: {stdout}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unresolved_metronome_output_port_fails_fast() {
    ensure_catalog();
    let dir = scratch("badout");
    project_metronome(&dir, "ghost-out", true);
    let started = Instant::now();
    let out = carma(&dir, &["metronome"]);
    assert!(
        !out.status.success(),
        "an unresolved metronome output must fail fast"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("metronome output port"),
        "must name the unresolved route, got: {stderr}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "must abort at start, not hang"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_rejects_bad_bpm_and_bars() {
    ensure_catalog();
    let dir = scratch("badargs");
    project_metronome(&dir, "out-main", true);
    for args in [
        &["metronome", "--bpm", "0"][..],
        &["metronome", "--bars", "0"][..],
    ] {
        let out = carma(&dir, args);
        assert!(!out.status.success(), "bad args must be rejected: {args:?}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sigint_stops_metronome_promptly() {
    ensure_catalog();
    let dir = scratch("sigint");
    project_metronome(&dir, "out-main", true);
    let child = Command::new(env!("CARGO_BIN_EXE_carma"))
        .env("CARMA_CAPTURE", "fake")
        .args(["metronome"])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma binary must start");
    std::thread::sleep(Duration::from_millis(300));
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill must run");
    assert!(kill.success(), "SIGINT must be deliverable");
    let out = child.wait_with_output().expect("carma must exit");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "Ctrl-C must stop the metronome cleanly\nstdout: {stdout}\nstderr: {stderr}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Runs `carma` in `dir` with `CARMA_CAPTURE=fake` and returns the outcome.
fn carma(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .env("CARMA_CAPTURE", "fake")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("carma must run")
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
const LABEL: &str = "metronome";
