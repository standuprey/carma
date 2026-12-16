//! Command-boundary scenarios for `carma create midi-track`: appending an
//! empty `"type":"midi"` track wired to the named bus (or the first one),
//! the fail-fast unknown-bus path, and the documented default name. The
//! create path is a direct document write (no daemon), so every scenario
//! runs `carma` as a subprocess without any daemon or device.

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("carma_midi_track_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_CAPTURE", "fake")
        .output()
        .unwrap()
}

/// A minimal project with one Master bus routed to an output port, safe to
/// play headless: ports surface, tempo/meter, empty tracks.
fn write_project(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "id": "out-1", "name": "Fake Headphones" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "gain": { "value": 1.0 }, "output": { "port": "out-1" } } }
  ],
  "tracks": []
}"#,
    )
    .unwrap();
    path
}

#[test]
fn create_midi_track_appends_a_playable_track_to_project_json() {
    let dir = scratch("ok");
    let path = write_project(&dir, "project.json");

    let out = carma(&dir, &["create", "midi-track"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!id.is_empty(), "the command must print the new track id");

    let text = std::fs::read_to_string(&path).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tracks = doc["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["id"], id);
    assert_eq!(tracks[0]["type"], "midi");
    assert_eq!(tracks[0]["name"], "Midi Track");
    assert_eq!(tracks[0]["channel"]["output"]["bus"], "bus-master");
    assert_eq!(tracks[0]["channel"]["gain"]["value"], 1.0);
    assert_eq!(tracks[0]["clips"], serde_json::json!([]));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_midi_track_takes_a_named_output_bus_and_fails_fast_on_unknown() {
    let dir = scratch("bus");
    write_project(&dir, "project.json");

    let out = carma(&dir, &["create", "midi-track", "--output", "bus-master"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bad = carma(&dir, &["create", "midi-track", "--output", "bus-nope"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("no bus with id bus-nope"), "stderr: {err}");
    std::fs::remove_dir_all(&dir).ok();
}
