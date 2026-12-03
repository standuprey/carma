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
      {{"id": "in-stereo", "name": "Fake Input 2", "direction": "input", "hardware_channels": [1, 2]}}
    ],
    "outputs": [
      {{"id": "out-main", "name": "Fake Headphones", "direction": "output", "hardware_channels": [1, 2]}}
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
